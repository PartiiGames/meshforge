use super::*;
use crate::attr::{AttrDomain, UV0};
use crate::math::Point3;

fn shell_volume(m: &Mesh, faces: &[crate::FaceId]) -> f64 {
    // f64 about the shell's first vertex (f32 about the origin loses the
    // sign of thin parts far from it).
    let o = m
        .position(m.face_vertices(faces[0]).next().unwrap())
        .map(f64::from);
    let rel = |p: Point3| [p[0] as f64 - o[0], p[1] as f64 - o[1], p[2] as f64 - o[2]];
    let mut v = 0.0f64;
    for &f in faces {
        let vs: Vec<[f64; 3]> = m.face_vertices(f).map(|x| rel(m.position(x))).collect();
        for i in 1..vs.len() - 1 {
            let (a, b, c) = (vs[0], vs[i], vs[i + 1]);
            let cr = [
                b[1] * c[2] - b[2] * c[1],
                b[2] * c[0] - b[0] * c[2],
                b[0] * c[1] - b[1] * c[0],
            ];
            v += (a[0] * cr[0] + a[1] * cr[1] + a[2] * cr[2]) / 6.0;
        }
    }
    v
}

pub(super) fn bbox(m: &Mesh) -> ([f32; 3], [f32; 3]) {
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
pub(super) fn check(o: &AssetOutput) {
    let m = &o.mesh;
    m.validate().expect("valid mesh");
    assert!(m.edges().all(|e| !m.is_boundary_edge(e)), "closed");
    let shells = m.shells();
    assert_eq!(shells.len(), o.shells, "shell count");
    for s in &shells {
        let tag = o.tags[o.face_tags[s[0].index()].trailing_zeros() as usize];
        let v = shell_volume(m, s);
        assert!(v > 0.0, "every shell faces outward: {tag} {v}");
    }
    // No two parts share a vertex position (a scorer that welds by
    // position would merge them into one non-manifold piece).
    let (lo, hi) = bbox(m);
    let diag = ((hi[0] - lo[0]).powi(2) + (hi[1] - lo[1]).powi(2) + (hi[2] - lo[2]).powi(2)).sqrt();
    let cell = (diag * 1e-6).max(1e-9); // the agentbench scorer's weld tolerance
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
        let flat = !matches!(
            kind,
            AssetKind::Barrel
                | AssetKind::LampPost
                | AssetKind::PotionBottle
                | AssetKind::Stool
                | AssetKind::Shield
        );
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
        (21, vec!["seat", "legs", "backrest"])
    );
    assert_eq!(
        names(AssetKind::Table, &d),
        (13, vec!["tabletop", "legs", "apron"])
    );
    assert_eq!(
        names(AssetKind::Barrel, &d),
        (34, vec!["body", "lid", "hoops"])
    );
    assert_eq!(
        names(AssetKind::Crate, &d),
        (41, vec!["body", "frame", "braces"])
    );
    assert_eq!(
        names(AssetKind::House, &d),
        (92, vec!["walls", "roof", "door", "windows", "chimney"])
    );
    let arms = AssetParams {
        arms: Some(true),
        ..d.clone()
    };
    assert_eq!(names(AssetKind::Chair, &arms).0, 25);
    let stool = AssetParams {
        back: Some(false),
        ..d.clone()
    };
    assert_eq!(names(AssetKind::Chair, &stool), (15, vec!["seat", "legs"]));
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
                shape: Some(AssetShape::Round),
                size: Some([1.2, 0.75, 1.2]),
                ..d.clone()
            },
        ),
        (
            AssetKind::Table,
            AssetParams {
                shape: Some(AssetShape::Round),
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
                shape: Some(AssetShape::Round),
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
    assert!(predict_asset_faces(AssetKind::House, &p).unwrap() < 12_000);
    let p = AssetParams {
        hoops: Some(8),
        segments: Some(128),
        ..AssetParams::default()
    };
    assert!(predict_asset_faces(AssetKind::Barrel, &p).unwrap() < 24_000);
}

#[test]
fn large_and_thin_assets_stay_outward_with_real_faces() {
    // Review finds: thin parts far from the origin flipped inward (f32
    // volume about the origin); extreme aspect ratios made zero-area faces.
    let cases: Vec<(AssetKind, [f32; 3], Option<RoofStyle>)> = vec![
        (
            AssetKind::House,
            [1000.0, 1000.0, 800.0],
            Some(RoofStyle::Flat),
        ),
        (
            AssetKind::House,
            [10000.0, 2000.0, 9000.0],
            Some(RoofStyle::Hip),
        ),
        (AssetKind::Crate, [10000.0, 10.0, 10000.0], None),
        (AssetKind::Chair, [0.02, 20.0, 0.02], None),
        (AssetKind::Crate, [10.0, 0.01, 0.01], None),
        (AssetKind::Table, [10000.0, 10.0, 9000.0], None),
        (AssetKind::Barrel, [0.6, 600.0, 0.6], None),
    ];
    for (k, size, roof) in cases {
        let p = AssetParams {
            size: Some(size),
            roof,
            center: [5000.0, 0.0, -4000.0],
            ..AssetParams::default()
        };
        let o = asset(k, &p).unwrap_or_else(|e| panic!("{k:?} {size:?}: {e}"));
        check(&o);
        let m = &o.mesh;
        for f in m.faces() {
            let v: Vec<Point3> = m.face_vertices(f).map(|x| m.position(x)).collect();
            let n = crate::ops::asset::build::newell_f64(&v);
            assert!(n > 0.0, "{k:?} {size:?}: zero-area face");
        }
    }
    let e = asset(
        AssetKind::Chair,
        &AssetParams {
            size: Some([0.02, 21.0, 0.02]),
            ..AssetParams::default()
        },
    )
    .unwrap_err();
    assert_eq!(e.field, "size");
}

#[cfg(feature = "command")]
#[test]
fn part_tags_survive_mirror_and_edits() {
    // Part tags are user tags, not built-in position bits: mirror (which
    // swaps top/bottom, front/back) and extrude leave them as they are.
    use crate::command::Session;
    let mut s = Session::new();
    let ok = |s: &mut Session, c: &str| {
        let v: serde_json::Value = serde_json::from_str(&s.apply_json(c)).unwrap();
        assert_eq!(v["ok"], true, "{c}: {v}");
        v
    };
    ok(&mut s, r#"{"op":"asset","kind":"table"}"#);
    ok(&mut s, r#"{"op":"asset","kind":"chair","center":[3,0,0]}"#);
    let count = |s: &mut Session, o: &str, t: &str| {
        let v = ok(
            s,
            &format!(r#"{{"op":"query","object":"{o}","include":["tags"]}}"#),
        );
        v["result"]["query"]["tags"][t].as_u64().unwrap_or(0)
    };
    let (top, back) = (
        count(&mut s, "table", "tabletop"),
        count(&mut s, "chair", "backrest"),
    );
    assert!(top > 0 && back > 0);
    ok(&mut s, r#"{"op":"mirror","object":"table","axis":"y"}"#);
    ok(&mut s, r#"{"op":"mirror","object":"chair","axis":"z"}"#);
    // Mirror joins a mirrored copy: twice the faces, all still tagged.
    assert_eq!(count(&mut s, "table", "tabletop"), 2 * top);
    assert_eq!(count(&mut s, "chair", "backrest"), 2 * back);
    let v = ok(
        &mut s,
        r#"{"op":"query","object":"table","include":["tags"]}"#,
    );
    assert!(
        v["result"]["query"]["tags"].get("top").is_none()
            || v["result"]["query"]["tags"]["top"] != v["result"]["query"]["tags"]["tabletop"]
    );
    ok(
        &mut s,
        r#"{"op":"select","object":"table","select":{"tag":"tabletop"}}"#,
    );
    ok(
        &mut s,
        r#"{"op":"extrude","object":"table","distance":0.01}"#,
    );
    assert!(count(&mut s, "table", "tabletop") >= top);
}
