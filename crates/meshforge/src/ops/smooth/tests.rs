use super::*;

fn perturbed_grid() -> Mesh {
    // Blender's 4 x 4 grid (size 2) with z = (index * 0.37) % 0.5.
    let mut m = Mesh::grid(3, 3, 2.0, 2.0);
    for i in 0..16u32 {
        m.pos[i as usize][2] = ((i as f64 * 0.37) % 0.5) as f32;
    }
    m
}

#[test]
fn one_pass_matches_blender_on_a_grid() {
    // Blender 5.0.1 mesh.vertices_smooth(factor=0.5, repeat=1), measured.
    let want_z = [
        0.2125, 0.2833, 0.2367, 0.1375, 0.375, 0.35, 0.22, 0.1117, 0.4383, 0.33, 0.2, 0.0917,
        0.4125, 0.3133, 0.1833, 0.0875,
    ];
    let mut m = perturbed_grid();
    let r = smooth_vertices(&mut m, None, &SmoothOptions::default());
    assert_eq!(r.moved, 16);
    for (i, z) in want_z.iter().enumerate() {
        assert!(
            (m.pos[i][2] - z).abs() < 1e-4,
            "{i}: {} vs {z}",
            m.pos[i][2]
        );
    }
    // Corners and sides pull in like Blender's.
    assert!((m.pos[0][0] + 0.8333).abs() < 1e-4 && (m.pos[0][1] + 0.8333).abs() < 1e-4);
    assert!((m.pos[1][1] + 0.8889).abs() < 1e-4 && (m.pos[1][0] + 0.3333).abs() < 1e-4);
}

#[test]
fn axes_and_pins_and_subsets() {
    let base = perturbed_grid();
    let mut m = base.clone();
    let o = SmoothOptions {
        axes: [false, false, true],
        ..Default::default()
    };
    smooth_vertices(&mut m, None, &o);
    for i in 0..16 {
        assert_eq!(m.pos[i][0], base.pos[i][0]);
        assert_eq!(m.pos[i][1], base.pos[i][1]);
    }
    let mut m = base.clone();
    let o = SmoothOptions {
        pin_boundary: true,
        repeat: 5,
        ..Default::default()
    };
    let r = smooth_vertices(&mut m, None, &o);
    assert_eq!(r.moved, 4);
    for i in [0usize, 1, 2, 3, 4, 7, 8, 11, 12, 13, 14, 15] {
        assert_eq!(m.pos[i], base.pos[i]);
    }
    let mut m = base.clone();
    let r = smooth_vertices(
        &mut m,
        Some(&[VertId(1), VertId(1), VertId(99)]),
        &SmoothOptions::default(),
    );
    assert_eq!(r.moved, 1);
    for i in 0..16 {
        assert_eq!(m.pos[i] == base.pos[i], i != 1, "{i}");
    }
    // Nothing to do.
    let mut m = base.clone();
    let o = SmoothOptions {
        factor: 0.0,
        ..Default::default()
    };
    assert_eq!(smooth_vertices(&mut m, None, &o).moved, 0);
    assert_eq!(m.pos, base.pos);
}

fn noisy_sphere() -> Mesh {
    let mut m = Mesh::uv_sphere(1.0, 32, 16);
    for (i, p) in m.pos.iter_mut().enumerate() {
        let h = (i as u64).wrapping_mul(2654435761) % (1 << 32);
        let d = 0.05 * (2.0 * h as f64 / 4294967296.0 - 1.0);
        *p = p.map(|x| (x as f64 * (1.0 + d)) as f32);
    }
    m
}

#[test]
fn preserve_volume_keeps_the_volume_and_still_smooths() {
    let base = noisy_sphere();
    let v0 = signed_volume(&base);
    let rough = |m: &Mesh| -> f64 {
        m.vertices()
            .map(|v| {
                let r = length(m.position(v)) as f64;
                (r - 1.0).abs()
            })
            .sum::<f64>()
    };
    let mut plain = base.clone();
    let o = SmoothOptions {
        repeat: 10,
        ..Default::default()
    };
    smooth_vertices(&mut plain, None, &o);
    assert!(signed_volume(&plain) < 0.97 * v0, "plain smoothing shrinks");
    let mut kept = base.clone();
    let r = smooth_vertices(
        &mut kept,
        None,
        &SmoothOptions {
            preserve_volume: true,
            ..o
        },
    );
    assert_eq!(r.volume_unkept, 0);
    assert!((r.volume_before - v0).abs() < 1e-9);
    assert!(
        ((signed_volume(&kept) - v0) / v0).abs() < 1e-5,
        "{} {v0}",
        signed_volume(&kept)
    );
    assert!((r.volume_after - signed_volume(&kept)).abs() < 1e-9);
    // Distance from the true sphere: plain smoothing shrinks it (about 3x
    // the noise), preserving the volume nearly halves the noise.
    assert!(rough(&plain) > 2.0 * rough(&base));
    assert!(rough(&kept) < 0.6 * rough(&base));
    // A subset keeps the volume too, and only it moves.
    let mut part = base.clone();
    let sub: Vec<VertId> = (100..300).map(VertId).collect();
    let r = smooth_vertices(
        &mut part,
        Some(&sub),
        &SmoothOptions {
            preserve_volume: true,
            ..o
        },
    );
    assert_eq!(r.volume_unkept, 0);
    let vp = signed_volume(&part);
    assert!(((vp - v0) / v0).abs() < 1e-5, "{vp} {v0}");
    for v in part.vertices() {
        if !(100..300).contains(&v.0) {
            assert_eq!(part.position(v), base.position(v));
        }
    }
    // Only z may move: the volume is still restored.
    let mut zonly = base.clone();
    let r = smooth_vertices(
        &mut zonly,
        None,
        &SmoothOptions {
            preserve_volume: true,
            axes: [false, false, true],
            ..o
        },
    );
    assert_eq!(r.volume_unkept, 0);
    assert!(((signed_volume(&zonly) - v0) / v0).abs() < 1e-5);
    // A flat sheet keeps its zero volume with no scaling: same as plain.
    let mut g = perturbed_grid();
    for p in &mut g.pos {
        p[2] = 0.0;
    }
    let mut flat = g.clone();
    smooth_vertices(&mut flat, None, &SmoothOptions::default());
    let r = smooth_vertices(
        &mut g,
        None,
        &SmoothOptions {
            preserve_volume: true,
            ..Default::default()
        },
    );
    assert_eq!(r.volume_unkept, 0);
    assert_eq!(g.pos, flat.pos);
}

fn cone() -> Mesh {
    // Blender's primitive_cone_add(vertices=5, depth=2): base ring at z=-1.
    let mut p: Vec<Point3> = (0..5)
        .map(|i| {
            let a = std::f32::consts::TAU * i as f32 / 5.0;
            [-a.sin(), a.cos(), -1.0]
        })
        .collect();
    p.push([0.0, 0.0, 1.0]);
    let mut f: Vec<Vec<u32>> = (0..5u32).map(|i| vec![i, (i + 1) % 5, 5]).collect();
    f.push(vec![4, 3, 2, 1, 0]);
    Mesh::from_polygons(&p, &f).unwrap()
}

#[test]
fn shrink_fatten_matches_blender_on_a_cone() {
    let base = cone();
    let mut m = base.clone();
    assert_eq!(shrink_fatten(&mut m, None, 0.1, false), 6);
    // Blender: apex +0.1 z, base vertices 0.1 along (.., .., -0.4203).
    let d = sub(m.pos[5], base.pos[5]);
    assert!((d[2] - 0.1).abs() < 1e-6 && d[0].abs() < 1e-6);
    for i in 0..5 {
        let d = sub(m.pos[i], base.pos[i]);
        assert!((length(d) - 0.1).abs() < 1e-5);
        assert!((d[2] + 0.04203).abs() < 1e-4, "{d:?}");
    }
    // Offset Even: Blender moved the apex 2.66673 x and the base 2.1082 x.
    let mut m = base.clone();
    shrink_fatten(&mut m, None, 0.1, true);
    assert!((length(sub(m.pos[5], base.pos[5])) / 0.1 - 2.66673).abs() < 1e-3);
    for i in 0..5 {
        let k = length(sub(m.pos[i], base.pos[i])) / 0.1;
        assert!((k - 2.1082).abs() < 1e-3, "{k}");
    }
    // Inwards, subset.
    let mut m = base.clone();
    assert_eq!(shrink_fatten(&mut m, Some(&[VertId(5)]), -0.25, false), 1);
    assert!((m.pos[5][2] - 0.75).abs() < 1e-6);
    assert_eq!(&m.pos[..5], &base.pos[..5]);
}
