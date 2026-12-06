use super::*;
use crate::attr::{AttrDomain, UV0};
use crate::math::Point3;

fn shell_volume(m: &Mesh, faces: &[crate::FaceId]) -> f64 {
    let mut v = 0.0f64;
    for &f in faces {
        let vs: Vec<Point3> = m.face_vertices(f).map(|x| m.position(x)).collect();
        for i in 1..vs.len() - 1 {
            let (a, b, c) = (vs[0], vs[i], vs[i + 1]);
            let cr = [
                b[1] * c[2] - b[2] * c[1],
                b[2] * c[0] - b[0] * c[2],
                b[0] * c[1] - b[1] * c[0],
            ];
            v += f64::from(a[0] * cr[0] + a[1] * cr[1] + a[2] * cr[2]) / 6.0;
        }
    }
    v
}

fn bbox(m: &Mesh) -> ([f32; 3], [f32; 3]) {
    let mut lo = [f32::MAX; 3];
    let mut hi = [f32::MIN; 3];
    for v in m.vertices() {
        let p = m.position(v);
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    (lo, hi)
}

/// Every shell closed and outward, valid mesh, uv0 on every corner, one
/// tag and one material per face, shells counted right.
fn check(o: &AssetOutput) {
    let m = &o.mesh;
    m.validate().expect("valid mesh");
    assert!(m.edges().all(|e| !m.is_boundary_edge(e)), "closed");
    let shells = m.shells();
    assert_eq!(shells.len(), o.shells, "shell count");
    for s in &shells {
        assert!(shell_volume(m, s) > 0.0, "every shell faces outward");
    }
    // No two parts share a vertex position (a scorer that welds by
    // position would merge them into one non-manifold piece).
    let (lo, hi) = bbox(m);
    let diag = ((hi[0] - lo[0]).powi(2) + (hi[1] - lo[1]).powi(2) + (hi[2] - lo[2]).powi(2)).sqrt();
    let cell = (diag * 1e-5).max(1e-9);
    let mut owner: std::collections::HashMap<[i64; 3], usize> = Default::default();
    for (si, s) in shells.iter().enumerate() {
        for &f in s {
            for v in m.face_vertices(f) {
                let p = m.position(v);
                let k = p.map(|c| (c / cell).round() as i64);
                for dx in -1..=1 {
                    for dy in -1..=1 {
                        for dz in -1..=1 {
                            if let Some(&o) = owner.get(&[k[0] + dx, k[1] + dy, k[2] + dz]) {
                                assert_eq!(o, si, "parts {o} and {si} share a vertex at {p:?}");
                            }
                        }
                    }
                }
                owner.insert(k, si);
            }
        }
    }
    assert!(m.attr(AttrDomain::Corner, UV0).is_some(), "uv0");
    assert_eq!(o.face_tags.len(), m.num_faces());
    assert_eq!(o.face_material.len(), m.num_faces());
    assert!(o.face_tags.iter().all(|&t| t != 0), "every face tagged");
    for (i, t) in o.tags.iter().enumerate() {
        assert!(o.face_tags.iter().any(|&x| x >> i & 1 == 1), "tag {t} used");
    }
}

fn near(a: [f32; 3], b: [f32; 3], eps: f32) -> bool {
    (0..3).all(|k| (a[k] - b[k]).abs() <= eps)
}

#[test]
fn defaults_are_closed_grounded_and_fill_their_size() {
    for kind in AssetKind::ALL {
        let o = asset(kind, &AssetParams::default()).unwrap();
        check(&o);
        let (lo, hi) = bbox(&o.mesh);
        assert!(lo[1].abs() < 1e-6, "{kind:?} grounded: {lo:?}");
        let s = kind.default_size();
        let size = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
        let flat = !matches!(kind, AssetKind::Barrel);
        if flat {
            if s[1].is_nan() {
                assert!(
                    near([size[0], 0.0, size[2]], [s[0], 0.0, s[2]], 1e-4),
                    "{kind:?} {size:?}"
                );
            } else {
                assert!(near(size, s, 1e-4), "{kind:?} {size:?} vs {s:?}");
            }
            assert!(
                near([lo[0] + hi[0], 0.0, lo[2] + hi[2]], [0.0; 3], 1e-4),
                "{kind:?} centred"
            );
        } else {
            // Round: the polygon fits inside the size and reaches it on z.
            assert!(size[0] <= s[0] + 1e-4 && size[2] <= s[2] + 1e-4, "{size:?}");
            assert!((size[2] - s[2]).abs() < 1e-4 && (size[1] - s[1]).abs() < 1e-5);
        }
    }
}

#[test]
fn part_counts_and_tags() {
    let names = |k: AssetKind, p: &AssetParams| {
        let o = asset(k, p).unwrap();
        (o.shells, o.tags.clone())
    };
    let d = AssetParams::default();
    assert_eq!(
        names(AssetKind::Chair, &d),
        (6, vec!["seat", "legs", "back"])
    );
    assert_eq!(
        names(AssetKind::Table, &d),
        (9, vec!["top", "legs", "apron"])
    );
    assert_eq!(
        names(AssetKind::Barrel, &d),
        (5, vec!["body", "lid", "hoops"])
    );
    assert_eq!(
        names(AssetKind::Crate, &d),
        (17, vec!["body", "frame", "braces"])
    );
    assert_eq!(
        names(AssetKind::House, &d),
        (8, vec!["walls", "roof", "door", "windows", "chimney"])
    );
    let arms = AssetParams {
        arms: Some(true),
        ..d.clone()
    };
    assert_eq!(names(AssetKind::Chair, &arms).0, 10);
    let stool = AssetParams {
        back: Some(false),
        ..d.clone()
    };
    assert_eq!(names(AssetKind::Chair, &stool), (5, vec!["seat", "legs"]));
}

#[test]
fn variants_build_clean() {
    let d = AssetParams::default();
    let cases: Vec<(AssetKind, AssetParams)> = vec![
        (
            AssetKind::Chair,
            AssetParams {
                arms: Some(true),
                size: Some([0.6, 1.0, 0.6]),
                seat_height: Some(0.42),
                ..d.clone()
            },
        ),
        (
            AssetKind::Chair,
            AssetParams {
                back: Some(false),
                size: Some([0.35, 0.7, 0.35]),
                ..d.clone()
            },
        ),
        (
            AssetKind::Table,
            AssetParams {
                shape: Some(TableShape::Round),
                size: Some([1.2, 0.75, 1.2]),
                ..d.clone()
            },
        ),
        (
            AssetKind::Table,
            AssetParams {
                shape: Some(TableShape::Round),
                segments: Some(7),
                ..d.clone()
            },
        ),
        (
            AssetKind::Table,
            AssetParams {
                apron: Some(false),
                ..d.clone()
            },
        ),
        (
            AssetKind::Barrel,
            AssetParams {
                hoops: Some(0),
                bulge: Some(0.0),
                ..d.clone()
            },
        ),
        (
            AssetKind::Barrel,
            AssetParams {
                hoops: Some(8),
                bulge: Some(0.5),
                segments: Some(6),
                ..d.clone()
            },
        ),
        (
            AssetKind::Barrel,
            AssetParams {
                hoops: Some(1),
                size: Some([0.5, 1.2, 0.7]),
                ..d.clone()
            },
        ),
        (
            AssetKind::Crate,
            AssetParams {
                braces: Some(false),
                size: Some([1.2, 0.5, 0.8]),
                ..d.clone()
            },
        ),
        (
            AssetKind::Crate,
            AssetParams {
                size: Some([0.01, 0.01, 0.01]),
                ..d.clone()
            },
        ),
        (
            AssetKind::House,
            AssetParams {
                roof: Some(RoofStyle::Hip),
                floors: Some(2),
                ..d.clone()
            },
        ),
        (
            AssetKind::House,
            AssetParams {
                roof: Some(RoofStyle::Hip),
                size: Some([5.0, 5.0, 5.0]),
                ..d.clone()
            },
        ),
        (
            AssetKind::House,
            AssetParams {
                roof: Some(RoofStyle::Hip),
                size: Some([5.0, 6.0, 8.0]),
                ..d.clone()
            },
        ),
        (
            AssetKind::House,
            AssetParams {
                roof: Some(RoofStyle::Flat),
                floors: Some(4),
                windows: Some(8),
                size: Some([12.0, 12.0, 8.0]),
                ..d.clone()
            },
        ),
        (
            AssetKind::House,
            AssetParams {
                door: Some(false),
                chimney: Some(false),
                windows: Some(0),
                ..d.clone()
            },
        ),
        (
            AssetKind::House,
            AssetParams {
                size: Some([6.0, 5.5, 5.0]),
                windows: Some(3),
                ..d.clone()
            },
        ),
        // Fuzz finds: a low, wide flat-roofed house (chimney taller than the
        // house); houses wider than 12.5 m (crossed roof-thickness bounds).
        (
            AssetKind::House,
            AssetParams {
                roof: Some(RoofStyle::Flat),
                size: Some([8.975, 0.65625, 8.21875]),
                windows: Some(2),
                ..d.clone()
            },
        ),
        (
            AssetKind::House,
            AssetParams {
                size: Some([40.0, 0.5, 30.0]),
                windows: Some(0),
                ..d.clone()
            },
        ),
        (
            AssetKind::House,
            AssetParams {
                roof: Some(RoofStyle::Hip),
                size: Some([200.0, 30.0, 150.0]),
                ..d.clone()
            },
        ),
    ];
    for (k, p) in cases {
        let o = asset(k, &p).unwrap_or_else(|e| panic!("{k:?} {p:?}: {e}"));
        check(&o);
        let (lo, hi) = bbox(&o.mesh);
        assert!(lo[1].abs() < 1e-6, "{k:?} grounded");
        if let (Some(s), true) = (p.size, k != AssetKind::Barrel && p.shape.is_none()) {
            let size = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
            assert!(
                near(size, s, 1e-4 * s[0].max(s[1]).max(s[2]).max(1.0)),
                "{k:?} {size:?} vs {s:?}"
            );
        }
    }
}

#[test]
fn placement_turns_about_the_base_centre() {
    let p = AssetParams {
        center: [2.0, 1.0, -3.0],
        rotate_deg: 90.0,
        ..AssetParams::default()
    };
    let o = asset(AssetKind::Table, &p).unwrap();
    let (lo, hi) = bbox(&o.mesh);
    // 1.6 x 0.9 turned a quarter: 0.9 along x, 1.6 along z.
    assert!(near(
        [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]],
        [0.9, 0.75, 1.6],
        1e-4
    ));
    assert!(near(
        [0.5 * (lo[0] + hi[0]), lo[1], 0.5 * (lo[2] + hi[2])],
        [2.0, 1.0, -3.0],
        1e-4
    ));
}

#[test]
fn deterministic() {
    for kind in AssetKind::ALL {
        let a = asset(kind, &AssetParams::default()).unwrap();
        let b = asset(kind, &AssetParams::default()).unwrap();
        let pa: Vec<_> = a.mesh.vertices().map(|v| a.mesh.position(v)).collect();
        let pb: Vec<_> = b.mesh.vertices().map(|v| b.mesh.position(v)).collect();
        assert_eq!(pa, pb);
        assert_eq!(a.face_tags, b.face_tags);
    }
}

#[test]
fn errors_name_the_field() {
    let d = AssetParams::default();
    let e = |k, p: AssetParams| asset(k, &p).unwrap_err().field;
    assert_eq!(
        e(
            AssetKind::Chair,
            AssetParams {
                hoops: Some(2),
                ..d.clone()
            }
        ),
        "hoops"
    );
    assert_eq!(
        e(
            AssetKind::Chair,
            AssetParams {
                seat_height: Some(0.05),
                ..d.clone()
            }
        ),
        "seat_height"
    );
    assert_eq!(
        e(
            AssetKind::Chair,
            AssetParams {
                back: Some(false),
                arms: Some(true),
                ..d.clone()
            }
        ),
        "arms"
    );
    assert_eq!(
        e(
            AssetKind::Chair,
            AssetParams {
                back: Some(false),
                seat_height: Some(0.4),
                ..d.clone()
            }
        ),
        "seat_height"
    );
    assert_eq!(
        e(
            AssetKind::Table,
            AssetParams {
                shape: Some(TableShape::Round),
                apron: Some(true),
                ..d.clone()
            }
        ),
        "apron"
    );
    assert_eq!(
        e(
            AssetKind::Barrel,
            AssetParams {
                hoops: Some(9),
                ..d.clone()
            }
        ),
        "hoops"
    );
    assert_eq!(
        e(
            AssetKind::Barrel,
            AssetParams {
                bulge: Some(f32::NAN),
                ..d.clone()
            }
        ),
        "bulge"
    );
    assert_eq!(
        e(
            AssetKind::Barrel,
            AssetParams {
                segments: Some(3),
                ..d.clone()
            }
        ),
        "segments"
    );
    assert_eq!(
        e(
            AssetKind::House,
            AssetParams {
                floors: Some(0),
                ..d.clone()
            }
        ),
        "floors"
    );
    assert_eq!(
        e(
            AssetKind::House,
            AssetParams {
                windows: Some(8),
                size: Some([2.0, 4.0, 2.0]),
                ..d.clone()
            }
        ),
        "windows"
    );
    assert_eq!(
        e(
            AssetKind::Crate,
            AssetParams {
                size: Some([1.0, -1.0, 1.0]),
                ..d.clone()
            }
        ),
        "size[1]"
    );
    assert_eq!(
        e(
            AssetKind::Crate,
            AssetParams {
                center: [f32::INFINITY, 0.0, 0.0],
                ..d.clone()
            }
        ),
        "center[0]"
    );
    assert_eq!(
        e(
            AssetKind::Crate,
            AssetParams {
                rotate_deg: f32::NAN,
                ..d
            }
        ),
        "rotate_deg"
    );
}

#[test]
fn faces_stay_small() {
    // The largest parameters still make a small mesh (the budget builds
    // the asset to predict it).
    let p = AssetParams {
        floors: Some(4),
        windows: Some(8),
        size: Some([40.0, 14.0, 12.0]),
        ..AssetParams::default()
    };
    assert!(predict_asset_faces(AssetKind::House, &p).unwrap() < 1000);
    let p = AssetParams {
        hoops: Some(8),
        segments: Some(128),
        ..AssetParams::default()
    };
    assert!(predict_asset_faces(AssetKind::Barrel, &p).unwrap() < 6000);
}
