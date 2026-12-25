//! Unit tests of simple deform, wave and lattice (the Blender comparison is
//! `tests/deform_blender.rs`).

use super::*;
use crate::modifiers::lattice::{
    lattice_deform, LatticeInterpolation, LatticeParams, LatticePoint,
};
use crate::modifiers::{Modifier, ModifierKind};

fn close(a: [f32; 3], b: [f64; 3], tol: f64) -> bool {
    (0..3).all(|k| (a[k] as f64 - b[k]).abs() <= tol)
}

/// A bar along z, 0.4 x 0.4 x 2, from z = 0 to 2, 8 rings.
fn bar() -> Mesh {
    // 4 vertices per ring, vertex 4 k + i.
    let ring = [[-0.2f32, -0.2], [0.2, -0.2], [0.2, 0.2], [-0.2, 0.2]];
    let mut p = Vec::new();
    for k in 0..=8 {
        for q in ring {
            p.push([q[0], q[1], k as f32 * 0.25]);
        }
    }
    let mut f: Vec<Vec<u32>> = Vec::new();
    for k in 0..8u32 {
        for i in 0..4u32 {
            let a = k * 4 + i;
            let b = k * 4 + (i + 1) % 4;
            f.push(vec![a, b, b + 4, a + 4]);
        }
    }
    f.push(vec![3, 2, 1, 0]);
    f.push(vec![32, 33, 34, 35]);
    let m = Mesh::from_polygons(&p, &f).unwrap();
    assert_eq!(m.num_vertices(), 36);
    m
}

fn sd(mode: SimpleDeformMode, axis: ModAxis) -> SimpleDeformParams {
    SimpleDeformParams {
        axis,
        ..SimpleDeformParams::new(mode)
    }
}

#[test]
fn twist_turns_by_the_angle_over_the_range() {
    let mut m = bar();
    let p = SimpleDeformParams {
        angle_deg: Some(90.0),
        ..sd(SimpleDeformMode::Twist, ModAxis::Z)
    };
    let r = simple_deform(&mut m, &p).unwrap();
    assert!(r.moved && r.warnings.is_empty());
    // Range 0..2: theta = 90 deg * z / 2. Top ring (z = 2) turns 90 degrees.
    let q = m.positions()[32]; // (-0.2, -0.2, 2) -> (0.2, -0.2, 2)
    assert!(close(q, [0.2, -0.2, 2.0], 1e-6), "{q:?}");
    let q = m.positions()[16 + 1]; // z = 1, (0.2, -0.2): 45 degrees
    let s = std::f64::consts::FRAC_1_SQRT_2;
    assert!(
        close(q, [0.2 * s + 0.2 * s, 0.2 * s - 0.2 * s, 1.0], 1e-6),
        "{q:?}"
    );
    // The bottom ring sits at z = 0: unchanged.
    assert_eq!(m.positions()[0], [-0.2, -0.2, 0.0]);
}

#[test]
fn limits_clamp_and_the_rest_follows_rigidly() {
    let mut m = bar();
    let p = SimpleDeformParams {
        angle_deg: Some(60.0),
        limits: [0.25, 0.5],
        ..sd(SimpleDeformMode::Twist, ModAxis::Z)
    };
    simple_deform(&mut m, &p).unwrap();
    // Above z = 1 every ring has the same turn as the ring at z = 1.
    let at = |k: usize| {
        let q = m.positions()[k * 4];
        (q[1] as f64).atan2(q[0] as f64)
    };
    for k in 4..=8 {
        assert!((at(k) - at(4)).abs() < 1e-6);
    }
    // Below z = 0.5 the same as at 0.5 (not zero: the angle is measured
    // from the origin).
    assert!((at(0) - at(2)).abs() < 1e-6);
    assert!((at(0) - (-0.75 * std::f64::consts::PI)).abs() > 0.1);
}

#[test]
fn bend_keeps_the_axis_length() {
    // A line of vertices along x (axis z): it becomes an arc of the same
    // length, ending at angle 90 degrees.
    // Two rows (z = 0 and z = 0.1; bend about z leaves z alone).
    let mut p: Vec<[f32; 3]> = (0..=10).map(|i| [i as f32 * 0.2, 0.0, 0.0]).collect();
    p.extend((0..=10).map(|i| [i as f32 * 0.2, 0.0, 0.1]));
    let quads: Vec<[u32; 4]> = (0..10).map(|i| [i, i + 1, i + 12, i + 11]).collect();
    let mut m = Mesh::from_polygons(&p, &quads).unwrap();
    let o = SimpleDeformParams {
        angle_deg: Some(90.0),
        ..sd(SimpleDeformMode::Bend, ModAxis::Z)
    };
    simple_deform(&mut m, &o).unwrap();
    let r = 2.0 / std::f64::consts::FRAC_PI_2;
    assert!(
        close(m.positions()[10], [r, r, 0.0], 1e-5),
        "{:?}",
        m.positions()[10]
    );
    let mut len = 0.0;
    for i in 0..10 {
        let (a, b) = (m.positions()[i], m.positions()[i + 1]);
        len += (0..3)
            .map(|k| ((a[k] - b[k]) as f64).powi(2))
            .sum::<f64>()
            .sqrt();
    }
    assert!((len - 2.0).abs() < 0.01, "{len}");
}

#[test]
fn taper_and_stretch_scale_across_the_axis() {
    let mut m = bar();
    let p = SimpleDeformParams {
        factor: Some(0.5),
        ..sd(SimpleDeformMode::Taper, ModAxis::Z)
    };
    simple_deform(&mut m, &p).unwrap();
    // s = 1 + 0.5 z / 2: top ring x 1.5.
    assert!(close(m.positions()[34], [0.3, 0.3, 2.0], 1e-6));
    let mut m = bar();
    let p = SimpleDeformParams {
        factor: Some(0.5),
        ..sd(SimpleDeformMode::Stretch, ModAxis::Z)
    };
    simple_deform(&mut m, &p).unwrap();
    // k = 0.25: z' = 1.25 z; across: 1 + k (z^2 - 1) = 1.75 at the top.
    assert!(
        close(m.positions()[34], [0.35, 0.35, 2.5], 1e-6),
        "{:?}",
        m.positions()[34]
    );
    // Lock y: only x scales.
    let mut m = bar();
    let p = SimpleDeformParams {
        factor: Some(0.5),
        lock: vec![ModAxis::Y, ModAxis::Z],
        ..sd(SimpleDeformMode::Stretch, ModAxis::Z)
    };
    simple_deform(&mut m, &p).unwrap();
    assert!(
        close(m.positions()[34], [0.35, 0.2, 2.5], 1e-6),
        "{:?}",
        m.positions()[34]
    );
}

#[test]
fn the_origin_moves_the_deform() {
    // Twisting about an origin equals moving the mesh, twisting about the
    // world origin and moving it back.
    let base = bar();
    let o = [0.3f32, -0.1, 0.5];
    let mut a = base.clone();
    let p = SimpleDeformParams {
        angle_deg: Some(75.0),
        origin: o,
        ..sd(SimpleDeformMode::Twist, ModAxis::Z)
    };
    simple_deform(&mut a, &p).unwrap();
    let mut b = base.clone();
    for q in b.positions_mut() {
        *q = [q[0] - o[0], q[1] - o[1], q[2] - o[2]];
    }
    simple_deform(
        &mut b,
        &SimpleDeformParams {
            origin: [0.0; 3],
            ..p.clone()
        },
    )
    .unwrap();
    for (x, y) in a.positions().iter().zip(b.positions()) {
        assert!(close(
            *x,
            [
                (y[0] + o[0]) as f64,
                (y[1] + o[1]) as f64,
                (y[2] + o[2]) as f64
            ],
            1e-5
        ));
    }
    // A rotated origin: a twist about its z, here turned to world x, is a
    // twist about world x.
    let mut c = base.clone();
    let px = SimpleDeformParams {
        angle_deg: Some(75.0),
        origin_rotate_deg: [0.0, 90.0, 0.0],
        ..sd(SimpleDeformMode::Twist, ModAxis::Z)
    };
    simple_deform(&mut c, &px).unwrap();
    let mut d = base.clone();
    let p2 = SimpleDeformParams {
        angle_deg: Some(75.0),
        ..sd(SimpleDeformMode::Twist, ModAxis::X)
    };
    simple_deform(&mut d, &p2).unwrap();
    // Rotating 90 degrees about y maps the local frame (-z, y, x): its
    // twist about local z is the axis-x twist.
    for (x, y) in c.positions().iter().zip(d.positions()) {
        assert!(close(*x, y.map(|c| c as f64), 1e-5), "{x:?} {y:?}");
    }
}

#[test]
fn nothing_to_deform_warns_and_leaves_the_mesh() {
    // Flat along the axis.
    let base = Mesh::grid(3, 3, 1.0, 1.0);
    let mut m = base.clone();
    let r = simple_deform(&mut m, &sd(SimpleDeformMode::Twist, ModAxis::Z)).unwrap();
    assert!(!r.moved && r.warnings[0].contains("empty"), "{r:?}");
    assert_eq!(m.positions(), base.positions());
    // Equal limits.
    let mut m = bar();
    let p = SimpleDeformParams {
        limits: [0.5, 0.5],
        ..sd(SimpleDeformMode::Taper, ModAxis::Z)
    };
    assert!(!simple_deform(&mut m, &p).unwrap().moved);
    // Zero angle.
    let p = SimpleDeformParams {
        angle_deg: Some(0.0),
        ..sd(SimpleDeformMode::Bend, ModAxis::Z)
    };
    let r = simple_deform(&mut m, &p).unwrap();
    assert!(r.warnings[0].contains("angle_deg is 0"));
    // Empty mesh.
    let mut e = Mesh::new();
    assert!(!simple_deform(&mut e, &p).unwrap().moved);
    assert!(!wave(&mut e, &WaveParams::default()).unwrap().moved);
    assert!(
        !lattice_deform(&mut e, &LatticeParams::default())
            .unwrap()
            .moved
    );
}

#[test]
fn bad_parameters_name_their_field() {
    let f = |p: SimpleDeformParams| p.validate().unwrap_err().0;
    let t = sd(SimpleDeformMode::Twist, ModAxis::Z);
    assert_eq!(
        f(SimpleDeformParams {
            factor: Some(1.0),
            ..t.clone()
        }),
        "factor"
    );
    assert_eq!(
        f(SimpleDeformParams {
            lock: vec![ModAxis::X],
            ..t.clone()
        }),
        "lock"
    );
    assert_eq!(
        f(SimpleDeformParams {
            angle_deg: Some(f32::NAN),
            ..t.clone()
        }),
        "angle_deg"
    );
    assert_eq!(
        f(SimpleDeformParams {
            limits: [0.6, 0.4],
            ..t.clone()
        }),
        "limits"
    );
    assert_eq!(
        f(SimpleDeformParams {
            limits: [0.0, 1.5],
            ..t.clone()
        }),
        "limits"
    );
    assert_eq!(
        f(SimpleDeformParams {
            origin: [f32::INFINITY, 0.0, 0.0],
            ..t.clone()
        }),
        "origin"
    );
    let tp = sd(SimpleDeformMode::Taper, ModAxis::Z);
    assert_eq!(
        f(SimpleDeformParams {
            angle_deg: Some(1.0),
            ..tp
        }),
        "angle_deg"
    );
    let w = |p: WaveParams| p.validate().unwrap_err().0;
    assert_eq!(
        w(WaveParams {
            width: 0.0,
            ..Default::default()
        }),
        "width"
    );
    assert_eq!(
        w(WaveParams {
            narrowness: -1.0,
            ..Default::default()
        }),
        "narrowness"
    );
    assert_eq!(
        w(WaveParams {
            time: f32::NAN,
            ..Default::default()
        }),
        "time"
    );
    let l = |p: LatticeParams| p.validate().unwrap_err().0;
    assert_eq!(
        l(LatticeParams {
            resolution: [1, 2, 2],
            ..Default::default()
        }),
        "resolution"
    );
    assert_eq!(
        l(LatticeParams {
            resolution: [2, 65, 2],
            ..Default::default()
        }),
        "resolution"
    );
    let pt = |index, offset, position| LatticePoint {
        index,
        offset,
        position,
    };
    let lp = |points| LatticeParams {
        points,
        ..Default::default()
    };
    assert_eq!(
        l(lp(vec![pt([2, 0, 0], Some([0.0; 3]), None)])),
        "points[0].index"
    );
    assert_eq!(l(lp(vec![pt([1, 0, 0], None, None)])), "points[0]");
    assert_eq!(
        l(lp(vec![pt([1, 0, 0], Some([0.0; 3]), Some([0.0; 3]))])),
        "points[0]"
    );
    assert_eq!(
        l(lp(vec![
            pt([1, 0, 0], Some([0.1; 3]), None),
            pt([1, 0, 0], Some([0.0; 3]), None)
        ])),
        "points[1].index"
    );
    assert_eq!(
        l(LatticeParams {
            bounds_min: Some([1.0, 0.0, 0.0]),
            bounds_max: Some([0.0, 1.0, 1.0]),
            ..Default::default()
        }),
        "bounds_max"
    );
    // Through the stack's validation: the static field and the path.
    let e = ModifierKind::Lattice(lp(vec![pt([0, 3, 0], Some([0.0; 3]), None)]))
        .validate()
        .unwrap_err();
    assert_eq!(e.field, "points");
    assert!(e.reason.starts_with("points[0].index:"), "{}", e.reason);
}

fn lattice_with(interp: LatticeInterpolation, points: Vec<LatticePoint>) -> LatticeParams {
    LatticeParams {
        resolution: [3, 3, 3],
        interpolation: interp,
        bounds_min: Some([-1.0; 3]),
        bounds_max: Some([1.0; 3]),
        points,
        strength: 1.0,
    }
}

#[test]
fn a_lattice_moved_as_a_whole_translates_the_mesh() {
    let base = Mesh::uv_sphere(1.3, 12, 8);
    let d = [0.25f32, -0.5, 0.125];
    for interp in [
        LatticeInterpolation::Bspline,
        LatticeInterpolation::Linear,
        LatticeInterpolation::CatmullRom,
        LatticeInterpolation::Cardinal,
    ] {
        let mut pts = Vec::new();
        for k in 0..3 {
            for j in 0..3 {
                for i in 0..3 {
                    pts.push(LatticePoint {
                        index: [i, j, k],
                        offset: Some(d),
                        position: None,
                    });
                }
            }
        }
        let mut m = base.clone();
        lattice_deform(&mut m, &lattice_with(interp, pts)).unwrap();
        for (a, b) in m.positions().iter().zip(base.positions()) {
            assert!(
                close(
                    *a,
                    [
                        (b[0] + d[0]) as f64,
                        (b[1] + d[1]) as f64,
                        (b[2] + d[2]) as f64
                    ],
                    1e-5
                ),
                "{interp:?}: {a:?} {b:?}"
            );
        }
    }
}

#[test]
fn interpolating_lattices_reach_their_points() {
    // A vertex at a lattice point's rest position follows it exactly with
    // linear, Catmull-Rom and cardinal; the B-spline smooths (2/3 of it,
    // to the power 3 for an interior point).
    let p = [
        [0.0f32, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [-1.0, -1.0, -1.0],
        [1.0, 1.0, 1.0],
    ];
    let base = Mesh::from_polygons(&p, &[[0u32, 1, 2], [3, 4, 0]]).unwrap();
    let pt = vec![LatticePoint {
        index: [1, 1, 1],
        offset: None,
        position: Some([0.1, 0.2, 0.3]),
    }];
    for (interp, want) in [
        (LatticeInterpolation::Linear, 1.0),
        (LatticeInterpolation::CatmullRom, 1.0),
        (LatticeInterpolation::Cardinal, 1.0),
        (LatticeInterpolation::Bspline, 8.0 / 27.0),
    ] {
        let mut m = base.clone();
        lattice_deform(&mut m, &lattice_with(interp, pt.clone())).unwrap();
        let q = m.positions()[0];
        assert!(
            close(q, [0.1 * want, 0.2 * want, 0.3 * want], 1e-6),
            "{interp:?} {q:?}"
        );
    }
}

#[test]
fn lattice_defaults_to_the_input_bounds_and_strength_scales() {
    let base = Mesh::uv_sphere(1.0, 16, 8);
    let pts = vec![LatticePoint {
        index: [1, 1, 1],
        offset: Some([0.0, 0.0, 0.5]),
        position: None,
    }];
    let mut a = base.clone();
    let mut p = LatticeParams {
        resolution: [3, 3, 3],
        interpolation: LatticeInterpolation::Linear,
        points: pts,
        ..Default::default()
    };
    lattice_deform(&mut a, &p).unwrap();
    // Linear: the centre would move fully; the poles (on the box faces'
    // centres) move by half (0.5 * 1 * 1 at t = 1, 1, 0 / 2).
    // The pole (0, 1, 0) lies on the box's top face, t = (1, 2, 1), where
    // the middle point's linear weight is 0: it stays.
    assert_eq!(a.positions()[0], base.positions()[0]);
    assert_ne!(a.positions(), base.positions());
    p.strength = 0.5;
    let mut b = base.clone();
    lattice_deform(&mut b, &p).unwrap();
    for ((x, y), o) in a
        .positions()
        .iter()
        .zip(b.positions())
        .zip(base.positions())
    {
        for k in 0..3 {
            assert!(((x[k] - o[k]) * 0.5 - (y[k] - o[k])).abs() < 1e-6);
        }
    }
    // No points: a warning, nothing moves.
    let mut c = base.clone();
    let r = lattice_deform(&mut c, &LatticeParams::default()).unwrap();
    assert!(!r.moved && r.warnings[0].contains("no lattice point"));
}

#[test]
fn wave_profile_and_cutoff() {
    // Vertex 4 is off the line (far in y) so the faces are not degenerate.
    let p: Vec<[f32; 3]> = vec![
        [0.0, 0.0, 0.0],
        [3.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0],
        [0.0, 5.0, 0.0],
    ];
    let base = Mesh::from_polygons(&p, &[[0u32, 2, 4], [2, 1, 4], [3, 0, 4]]).unwrap();
    let w = WaveParams {
        speed: 0.0,
        width: 1.5,
        narrowness: 1.5,
        height: 0.5,
        cyclic: false,
        ..Default::default()
    };
    let mut m = base.clone();
    wave(&mut m, &w).unwrap();
    let e = (-(1.5f64 * 1.5).powi(2)).exp();
    assert!((m.positions()[0][2] as f64 - 0.5 * (1.0 - e)).abs() < 1e-6);
    assert_eq!(m.positions()[1][2], 0.0, "beyond the width");
    let at1 = 0.5 * ((-(1.5f64).powi(2)).exp() - e);
    assert!((m.positions()[2][2] as f64 - at1).abs() < 1e-6);
    // Radial: x = -1 is distance 1 too.
    assert_eq!(m.positions()[3][2], m.positions()[2][2]);
    // X only: signed, so x = -1 sits behind the crest; cyclic repeats it.
    let mut m = base.clone();
    wave(
        &mut m,
        &WaveParams {
            motion_y: false,
            cyclic: true,
            ..w.clone()
        },
    )
    .unwrap();
    assert_eq!(m.positions()[1][2], 0.0, "ahead of the front");
    assert!(m.positions()[3][2] > 0.0);
    // Lifetime: halfway through the damping, 1 - sqrt(1/2).
    let mut m = base.clone();
    wave(
        &mut m,
        &WaveParams {
            lifetime: 2.0,
            damping_time: 4.0,
            time: 4.0,
            ..w.clone()
        },
    )
    .unwrap();
    let f = 1.0 - 0.5f64.sqrt();
    assert!((m.positions()[0][2] as f64 - 0.5 * (1.0 - e) * f).abs() < 1e-6);
    // Dead: nothing moves, a warning.
    let mut m = base.clone();
    let r = wave(
        &mut m,
        &WaveParams {
            lifetime: 2.0,
            damping_time: 4.0,
            time: 7.0,
            ..w.clone()
        },
    )
    .unwrap();
    assert!(!r.moved && r.warnings[0].contains("died"));
}

#[test]
fn wave_along_normals_moves_a_sphere_outwards() {
    let base = Mesh::uv_sphere(1.0, 16, 8);
    let mut m = base.clone();
    let w = WaveParams {
        along_normals: true,
        speed: 0.0,
        width: 3.0,
        narrowness: 0.1,
        ..Default::default()
    };
    wave(&mut m, &w).unwrap();
    for (a, b) in m.positions().iter().zip(base.positions()) {
        let ra = a.iter().map(|c| c * c).sum::<f32>().sqrt();
        assert!(ra > 1.0 + 1e-3, "{a:?} from {b:?}");
    }
    // Only z of the normals.
    let mut m = base.clone();
    wave(
        &mut m,
        &WaveParams {
            normal_axes: vec![ModAxis::Z],
            ..w.clone()
        },
    )
    .unwrap();
    for (a, b) in m.positions().iter().zip(base.positions()) {
        assert_eq!((a[0], a[1]), (b[0], b[1]));
    }
}

#[test]
fn deforms_keep_topology_drop_stale_normals_and_skip_dead_slots() {
    let mut base = bar();
    crate::ops::recompute_normals(&mut base);
    let faces = base.num_faces();
    let kinds = [
        ModifierKind::SimpleDeform(SimpleDeformParams {
            axis: ModAxis::Z,
            ..SimpleDeformParams::new(SimpleDeformMode::Twist)
        }),
        ModifierKind::Wave(WaveParams {
            time: 2.0,
            ..Default::default()
        }),
        ModifierKind::Lattice(LatticeParams {
            points: vec![LatticePoint {
                index: [1, 1, 1],
                offset: Some([0.1, 0.0, 0.0]),
                position: None,
            }],
            ..Default::default()
        }),
    ];
    for k in &kinds {
        let mut m = base.clone();
        assert_eq!(k.predict_faces(&m), Some(faces));
        let out = k.apply(&mut m).unwrap();
        assert!(!out.renumbered && out.warnings.is_empty(), "{out:?}");
        assert_eq!(m.num_faces(), faces);
        assert!(m
            .attr(crate::attr::AttrDomain::Corner, crate::attr::NORMAL)
            .is_none());
        assert!(m
            .attr(crate::attr::AttrDomain::Vertex, crate::attr::NORMAL)
            .is_none());
        assert_ne!(m.positions(), base.positions());
        m.validate().unwrap();
    }
    // Dead slots keep their stale positions and do not count in the
    // range: a far triangle, deleted with its vertices.
    let mut p: Vec<[f32; 3]> = bar().positions().to_vec();
    p.extend([[0.0, 0.0, 100.0], [1.0, 0.0, 100.0], [0.0, 1.0, 100.0]]);
    let mut f: Vec<Vec<u32>> = bar()
        .faces()
        .map(|fc| bar().face_vertices(fc).map(|v| v.0).collect())
        .collect();
    f.push(vec![36, 37, 38]);
    let mut g = Mesh::from_polygons(&p, &f).unwrap();
    let last = crate::FaceId(g.face_slots() as u32 - 1);
    g.delete_face(last, true).unwrap();
    assert_eq!(g.num_vertices(), 36);
    let taper = SimpleDeformParams {
        axis: ModAxis::Z,
        factor: Some(0.5),
        ..SimpleDeformParams::new(SimpleDeformMode::Taper)
    };
    simple_deform(&mut g, &taper).unwrap();
    let mut h = bar();
    simple_deform(&mut h, &taper).unwrap();
    assert_eq!(&g.positions()[..36], h.positions());
    assert_eq!(&g.positions()[36..], &p[36..]);
}

#[cfg(feature = "command")]
#[test]
fn deform_kinds_round_trip_as_json() {
    let src = [
        r#"{"type":"simple_deform","mode":"bend","angle_deg":30,"axis":"y","limits":[0.1,0.9],"origin":[1,0,0],"origin_rotate_deg":[0,0,45]}"#,
        r#"{"type":"simple_deform","mode":"stretch","factor":0.2,"lock":["x"]}"#,
        r#"{"type":"lattice","resolution":[3,4,5],"interpolation":"cardinal","bounds_min":[-1,-1,-1],"bounds_max":[1,1,1],"points":[{"index":[1,2,3],"offset":[0,0,1]},{"index":[0,0,0],"position":[-2,-1,-1]}],"strength":0.5}"#,
        r#"{"type":"wave","height":0.2,"time":4.5,"start":[1,2],"motion_y":false,"along_normals":true,"normal_axes":["z"]}"#,
    ];
    for s in src {
        let k: ModifierKind = serde_json::from_str(s).unwrap();
        k.validate().unwrap();
        let back = serde_json::to_value(&k).unwrap();
        let k2: ModifierKind = serde_json::from_value(back.clone()).unwrap();
        assert_eq!(k, k2, "{back}");
        assert_eq!(k.cache_key(), k2.cache_key());
    }
    // Defaults fill in.
    let k: ModifierKind = serde_json::from_str(r#"{"type":"wave"}"#).unwrap();
    assert_eq!(k, ModifierKind::Wave(WaveParams::default()));
    let k: ModifierKind = serde_json::from_str(r#"{"type":"lattice"}"#).unwrap();
    assert_eq!(k, ModifierKind::Lattice(LatticeParams::default()));
    let k: ModifierKind =
        serde_json::from_str(r#"{"type":"simple_deform","mode":"twist"}"#).unwrap();
    assert_eq!(
        k,
        ModifierKind::SimpleDeform(SimpleDeformParams::new(SimpleDeformMode::Twist))
    );
    // Unknown keys are refused.
    assert!(serde_json::from_str::<ModifierKind>(r#"{"type":"wave","amplitude":1}"#).is_err());
    assert!(serde_json::from_str::<ModifierKind>(
        r#"{"type":"lattice","points":[{"index":[0,0,0],"offset":[0,0,0],"weight":1}]}"#
    )
    .is_err());
}

#[test]
fn lattice_sparse_and_dense_sums_agree_bit_for_bit() {
    let base = Mesh::uv_sphere(1.0, 24, 12);
    for interpolation in [
        LatticeInterpolation::Bspline,
        LatticeInterpolation::Linear,
        LatticeInterpolation::CatmullRom,
        LatticeInterpolation::Cardinal,
    ] {
        let p = LatticeParams {
            resolution: [4, 5, 3],
            interpolation,
            // Smaller than the sphere, so some vertices fold onto the ends.
            bounds_min: Some([-0.8, -0.9, -0.7]),
            bounds_max: Some([0.8, 0.6, 0.9]),
            points: vec![
                LatticePoint {
                    index: [1, 2, 1],
                    offset: Some([0.2, -0.1, 0.3]),
                    position: None,
                },
                LatticePoint {
                    index: [3, 4, 2],
                    offset: Some([-0.3, 0.0, 0.1]),
                    position: None,
                },
                LatticePoint {
                    index: [0, 0, 0],
                    offset: Some([0.0, 0.0, 0.0]),
                    position: None,
                },
                LatticePoint {
                    index: [2, 1, 2],
                    offset: None,
                    position: Some([0.5, 0.0, 1.2]),
                },
            ],
            strength: 0.8,
        };
        let (mut a, mut b) = (base.clone(), base.clone());
        crate::modifiers::lattice::deform_with(&mut a, &p, usize::MAX).unwrap();
        crate::modifiers::lattice::deform_with(&mut b, &p, 0).unwrap();
        assert_ne!(a.positions(), base.positions());
        let bits = |m: &Mesh| -> Vec<[u32; 3]> {
            m.positions().iter().map(|q| q.map(f32::to_bits)).collect()
        };
        assert_eq!(bits(&a), bits(&b), "{interpolation:?}");
    }
}

#[test]
fn tiny_bends_stay_on_their_circle() {
    // The line along x of bend_keeps_the_axis_length, bent by tiny angles:
    // the radius 1/k is huge, and the end must still land on the arc (the
    // radius form would lose it to cancellation at 1e-12 degrees).
    let mut p: Vec<[f32; 3]> = (0..=10).map(|i| [i as f32 * 0.2, 0.0, 0.0]).collect();
    p.extend((0..=10).map(|i| [i as f32 * 0.2, 0.0, 0.1]));
    let quads: Vec<[u32; 4]> = (0..10).map(|i| [i, i + 1, i + 12, i + 11]).collect();
    let base = Mesh::from_polygons(&p, &quads).unwrap();
    for deg in [1e-12f32, 1e-6, 0.04, 0.06, 1.0] {
        let mut m = base.clone();
        let o = SimpleDeformParams {
            angle_deg: Some(deg),
            ..sd(SimpleDeformMode::Bend, ModAxis::Z)
        };
        simple_deform(&mut m, &o).unwrap();
        let th = (deg as f64).to_radians();
        for i in [3usize, 10] {
            let x = 0.2 * i as f64;
            let a = th * x / 2.0;
            // Arc point at length x on the circle of radius 2/th.
            let want = [x * a.sin() / a, x * (a / 2.0).sin().powi(2) * 2.0 / a, 0.0];
            assert!(
                close(m.positions()[i], want, 1e-6),
                "{deg}° vertex {i}: {:?} vs {want:?}",
                m.positions()[i]
            );
        }
    }
}

#[test]
fn lattice_far_outside_tiny_bounds_moves_by_the_end_displacement() {
    // Bounds far smaller than the mesh: every vertex is hundreds of
    // millions of cells outside, and must move with the end points (all
    // moved by the same offset here), not 8/3 times as far.
    let mut m = Mesh::uv_sphere(1.0, 12, 6);
    let base = m.clone();
    let points = (0..8u32)
        .map(|f| LatticePoint {
            index: [f & 1, (f >> 1) & 1, f >> 2],
            offset: Some([0.1, -0.05, 0.02]),
            position: None,
        })
        .collect();
    let p = LatticeParams {
        bounds_min: Some([-1e-9, -1e-9, -1e-9]),
        bounds_max: Some([1e-9, 1e-9, 1e-9]),
        points,
        ..LatticeParams::default()
    };
    lattice_deform(&mut m, &p).unwrap();
    for (a, b) in m.positions().iter().zip(base.positions()) {
        let want = [b[0] as f64 + 0.1, b[1] as f64 - 0.05, b[2] as f64 + 0.02];
        assert!(close(*a, want, 1e-6), "{a:?} vs {want:?}");
    }
}

#[test]
fn a_flat_mesh_sits_at_the_lattice_middle_layer() {
    // A flat grid (no z extent) in a 3x3x3 lattice: t_z is the middle, 1.
    // The middle vertex has t = (1, 1, 1) and B-spline weight 2/3 per axis
    // on point [1, 1, 1].
    let mut m = Mesh::grid(4, 4, 2.0, 2.0);
    let c = m
        .positions()
        .iter()
        .position(|q| q[0].abs() < 1e-6 && q[1].abs() < 1e-6)
        .expect("a middle vertex");
    let z0 = m.positions()[c][2] as f64;
    let p = LatticeParams {
        resolution: [3, 3, 3],
        points: vec![LatticePoint {
            index: [1, 1, 1],
            offset: Some([0.0, 0.0, 0.5]),
            position: None,
        }],
        ..LatticeParams::default()
    };
    lattice_deform(&mut m, &p).unwrap();
    let w = (2.0f64 / 3.0).powi(3);
    assert!(
        close(m.positions()[c], [0.0, 0.0, z0 + 0.5 * w], 1e-6),
        "{:?}",
        m.positions()[c]
    );
}

#[test]
fn a_flat_wave_warns() {
    let mut m = Mesh::grid(4, 4, 2.0, 2.0);
    let w = WaveParams {
        narrowness: 0.0,
        time: 3.0,
        ..WaveParams::default()
    };
    let r = wave(&mut m, &w).unwrap();
    assert!(
        r.warnings.iter().any(|s| s.contains("narrowness is 0")),
        "{:?}",
        r.warnings
    );
    assert_eq!(m.positions(), Mesh::grid(4, 4, 2.0, 2.0).positions());
}

/// A bar along z like [`bar`] with `rings` rings of 4 vertices, scrambled
/// by `perm` (vertex `i` of the plain bar is vertex `perm(i)`).
fn bar_scrambled(rings: u32, perm: impl Fn(u32) -> u32) -> Mesh {
    let ring = [[-0.2f32, -0.2], [0.2, -0.2], [0.2, 0.2], [-0.2, 0.2]];
    let n = 4 * (rings + 1);
    let mut p = vec![[0.0f32; 3]; n as usize];
    for k in 0..=rings {
        for (i, q) in ring.iter().enumerate() {
            p[perm(k * 4 + i as u32) as usize] = [q[0], q[1], 2.0 * k as f32 / rings as f32];
        }
    }
    let mut f: Vec<Vec<u32>> = Vec::new();
    for k in 0..rings {
        for i in 0..4u32 {
            let a = k * 4 + i;
            let b = k * 4 + (i + 1) % 4;
            f.push([a, b, b + 4, a + 4].map(&perm).to_vec());
        }
    }
    Mesh::from_polygons(&p, &f).unwrap()
}

#[test]
fn shared_angles_give_the_bits_of_angles_alone() {
    // A bar's rings share their twist and bend angles, so a chunk reuses
    // the trigonometry of the vertex before; scrambled, no two neighbours
    // share one. Each vertex must land on the same bits either way, in
    // every mode, the tiny-bend form included, across several runs of the
    // range scan (over 8192 vertices).
    for rings in [8u32, 2600] {
        let n = 4 * (rings + 1);
        let perm = move |i: u32| (i as u64 * 7919 % n as u64) as u32;
        assert_ne!(n % 7919, 0);
        let (plain, mixed) = (bar_scrambled(rings, |i| i), bar_scrambled(rings, perm));
        let cases = [
            sd(SimpleDeformMode::Twist, ModAxis::Z),
            sd(SimpleDeformMode::Bend, ModAxis::X),
            SimpleDeformParams {
                angle_deg: Some(1e-6),
                ..sd(SimpleDeformMode::Bend, ModAxis::X)
            },
            SimpleDeformParams {
                limits: [0.2, 0.7],
                origin_rotate_deg: [5.0, 0.0, 10.0],
                ..sd(SimpleDeformMode::Bend, ModAxis::Y)
            },
            sd(SimpleDeformMode::Taper, ModAxis::Z),
            sd(SimpleDeformMode::Stretch, ModAxis::Z),
        ];
        for o in &cases {
            let (mut a, mut b) = (plain.clone(), mixed.clone());
            simple_deform(&mut a, o).unwrap();
            simple_deform(&mut b, o).unwrap();
            for i in 0..n {
                let (pa, pb) = (a.positions()[i as usize], b.positions()[perm(i) as usize]);
                assert_eq!(pa.map(f32::to_bits), pb.map(f32::to_bits), "{o:?} vertex {i}");
            }
        }
    }
}
