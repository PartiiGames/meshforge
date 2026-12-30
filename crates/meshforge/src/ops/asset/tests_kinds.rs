//! Tests for every kind's fit, parts and scorer checks, and a sweep of
//! sizes and parameters over the kinds added after the first five.

use super::boulder::EYES;
use super::tests::{bbox, check};
use super::*;
use crate::math::Point3;

/// Whether the asset's x extent may fall short of the size (a polygon
/// round part inscribed in it), and the same for its height.
fn round_parts(kind: AssetKind, p: &AssetParams) -> (bool, bool) {
    let shape = p.shape;
    let round_x = match kind {
        AssetKind::Barrel | AssetKind::LampPost | AssetKind::PotionBottle => true,
        AssetKind::Stool => shape != Some(AssetShape::Rect),
        AssetKind::Table => shape == Some(AssetShape::Round),
        AssetKind::Shield => shape.unwrap_or(AssetShape::Round) == AssetShape::Round,
        _ => false,
    };
    let round_y =
        kind == AssetKind::Shield && shape.unwrap_or(AssetShape::Round) == AssetShape::Round;
    (round_x, round_y)
}

/// Stands on `center`'s height, fills the size (round parts inside it),
/// base centred on `center` (no turn).
fn fits(kind: AssetKind, p: &AssetParams, o: &AssetOutput) {
    let s = p.size.unwrap_or(match (kind, p.shape) {
        (AssetKind::Tree, Some(AssetShape::Cone)) => [2.0, 4.0, 2.0],
        (AssetKind::Tree, Some(AssetShape::Palm)) => [3.0, 4.0, 3.0],
        _ => kind.default_size(),
    });
    let (lo, hi) = bbox(&o.mesh);
    let c = p.center;
    let tol = 1e-4 * s[0].max(s[1]).max(s[2]).max(1.0) + 1e-4 * c[0].abs().max(c[2].abs());
    let tag = format!("{kind:?} {p:?}");
    assert!((lo[1] - c[1]).abs() <= tol, "{tag}: grounded {lo:?}");
    let size = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
    let (rx, ry) = round_parts(kind, p);
    // An odd step count reaches +z but not -z.
    let rz = rx && p.segments.unwrap_or(DEF_SEGMENTS) % 2 == 1;
    let ok = |got: f32, want: f32, inside: bool| {
        if inside {
            got <= want + tol && got > 0.5 * want
        } else {
            (got - want).abs() <= tol
        }
    };
    assert!(ok(size[0], s[0], rx), "{tag}: x {size:?} vs {s:?}");
    if !s[1].is_nan() {
        assert!(ok(size[1], s[1], ry), "{tag}: y {size:?} vs {s:?}");
    }
    assert!(ok(size[2], s[2], rz), "{tag}: z {size:?} vs {s:?}");
    if !rx {
        assert!(
            (lo[0] + hi[0] - 2.0 * c[0]).abs() <= 2.0 * tol,
            "{tag}: centred x"
        );
    }
    if !rz {
        assert!(
            (lo[2] + hi[2] - 2.0 * c[2]).abs() <= 2.0 * tol,
            "{tag}: centred z"
        );
    }
}

fn no_zero_area_faces(o: &AssetOutput, tag: &str) {
    let m = &o.mesh;
    for f in m.faces() {
        let v: Vec<Point3> = m.face_vertices(f).map(|x| m.position(x)).collect();
        assert!(build::newell_f64(&v) > 0.0, "{tag}: zero-area face");
    }
}

fn tris(o: &AssetOutput) -> usize {
    o.mesh
        .faces()
        .map(|f| o.mesh.face_vertices(f).count() - 2)
        .sum()
}

#[test]
fn new_kinds_parts_and_tags() {
    let d = AssetParams::default();
    let names = |k: AssetKind| {
        let o = asset(k, &d).unwrap();
        (o.shells, o.tags.clone())
    };
    use AssetKind::*;
    assert_eq!(names(Fence), (22, vec!["posts", "rails", "pickets"]));
    assert_eq!(
        names(LampPost),
        (11, vec!["base", "pole", "lamp", "lamp_cap"])
    );
    assert_eq!(names(PotionBottle), (5, vec!["bottle", "liquid", "cork"]));
    assert_eq!(names(Sword), (5, vec!["pommel", "grip", "guard", "blade"]));
    assert_eq!(names(Axe), (12, vec!["handle", "head"]));
    assert_eq!(names(Shield), (7, vec!["board", "rim", "boss"]));
    assert_eq!(names(Stool), (9, vec!["seat", "legs", "rungs"]));
    assert_eq!(
        names(Staircase),
        (67, vec!["treads", "stringers", "posts", "handrails"])
    );
    assert_eq!(
        names(Bridge),
        (49, vec!["planks", "beams", "posts", "handrails"])
    );
    assert_eq!(names(Tree), (8, vec!["trunk", "branches", "leaves"]));
    assert_eq!(names(Rock), (1, vec!["rocks"]));
    let with = |k: AssetKind, p: AssetParams| asset(k, &p).unwrap().shells;
    assert_eq!(
        with(
            Fence,
            AssetParams {
                panels: Some(1),
                pickets: Some(0),
                ..d.clone()
            }
        ),
        4
    );
    assert_eq!(
        with(
            PotionBottle,
            AssetParams {
                fill: Some(0.0),
                ..d.clone()
            }
        ),
        4
    );
    for (shape, n) in [(AssetShape::Heater, 6), (AssetShape::Rect, 7)] {
        assert_eq!(
            with(
                Shield,
                AssetParams {
                    shape: Some(shape),
                    ..d.clone()
                }
            ),
            n
        );
    }
    assert_eq!(
        with(
            Stool,
            AssetParams {
                legs: Some(4),
                rungs: Some(false),
                ..d.clone()
            }
        ),
        7
    );
    assert_eq!(
        with(
            Staircase,
            AssetParams {
                steps: Some(5),
                rails: Some(false),
                ..d.clone()
            }
        ),
        22
    );
    // No rails: the corner legs only (4), planks, beams and braces.
    assert_eq!(
        with(
            Bridge,
            AssetParams {
                rails: Some(false),
                ..d.clone()
            }
        ),
        17 + 8 + 4
    );
}

/// No outline of a stringer crosses itself, however thick the posts are
/// beside the treads.
#[test]
fn stringers_have_simple_outlines() {
    let mut seen = 0;
    for size in [[1.0, 3.0, 3.6], [1.0; 3], [10.0; 3], [3.0, 1.0, 1.0]] {
        for steps in 2..=64 {
            for rails in [true, false] {
                let p = AssetParams {
                    size: Some(size),
                    steps: Some(steps),
                    rails: Some(rails),
                    ..AssetParams::default()
                };
                let o = asset(AssetKind::Staircase, &p).unwrap();
                let tag = o.tags.iter().position(|t| *t == "stringers").unwrap();
                for f in o.mesh.faces() {
                    let q: Vec<[f64; 2]> = o
                        .mesh
                        .face_vertices(f)
                        .map(|v| o.mesh.position(v))
                        .map(|p| [f64::from(p[2]), f64::from(p[1])])
                        .collect();
                    if o.face_tags[f.index()] >> tag & 1 == 0 || q.len() < 5 {
                        continue;
                    }
                    seen += 1;
                    let n = q.len();
                    // Which side of `ab` the point `c` lies on.
                    let side = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| {
                        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
                    };
                    for i in 0..n {
                        for j in i + 2..n {
                            let (a, b, c, d) = (q[i], q[(i + 1) % n], q[j], q[(j + 1) % n]);
                            let cross = side(a, b, c) * side(a, b, d) < 0.0
                                && side(c, d, a) * side(c, d, b) < 0.0;
                            assert!(!cross, "{size:?} {steps} {rails}: {q:?}");
                        }
                    }
                }
            }
        }
    }
    assert!(seen > 500, "{seen}");
}

/// A full bottle's liquid ends in one ring, not in two a rounding step apart.
#[test]
fn a_full_potion_has_no_sliver_ring() {
    for size in [[0.1, 0.18, 0.1], [1.0, 1.8, 1.0], [0.37, 0.71, 0.29]] {
        let p = AssetParams {
            size: Some(size),
            fill: Some(1.0),
            ..AssetParams::default()
        };
        let m = asset(AssetKind::PotionBottle, &p).unwrap().mesh;
        for e in m.edges() {
            let (a, b) = m.edge_vertices(e);
            let (a, b) = (m.position(a), m.position(b));
            let l = (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>().sqrt();
            assert!(l > 1e-4 * size[1], "{size:?}: an edge of {l}");
        }
    }
}

/// The looks of 0.7.0, which its session files need: the parts they had.
#[test]
fn the_looks_of_070_keep_their_parts() {
    use AssetKind::*;
    let d = AssetParams::default();
    let shells = |k: AssetKind, p: &AssetParams| {
        let o = asset_070(k, p).unwrap();
        check(&o);
        o.shells
    };
    for (k, n) in [
        (PotionBottle, 4),
        (Sword, 4),
        (Axe, 5),
        (Staircase, 30),
        (Bridge, 37),
        (Rock, 1),
        (Lantern, 16),
    ] {
        assert_eq!(shells(k, &d), n, "{k:?}");
        let (a, b) = (asset(k, &d).unwrap(), asset_070(k, &d).unwrap());
        assert_eq!(a.tags, b.tags, "{k:?}");
    }
    let empty = AssetParams {
        fill: Some(0.0),
        ..d.clone()
    };
    assert_eq!(shells(PotionBottle, &empty), 3);
    let bare = AssetParams {
        rails: Some(false),
        ..d.clone()
    };
    assert_eq!(shells(Bridge, &bare), 17 + 2 + 4);
    let bare = AssetParams {
        steps: Some(5),
        ..bare
    };
    assert_eq!(shells(Staircase, &bare), 7);
    // The others have one look.
    for k in AssetKind::ALL {
        if ![PotionBottle, Sword, Axe, Staircase, Bridge, Rock, Lantern].contains(&k) {
            let (a, b) = (asset(k, &d).unwrap(), asset_070(k, &d).unwrap());
            assert_eq!(a.mesh.positions(), b.mesh.positions(), "{k:?}");
        }
    }
}

/// Rules in the agent benchmark's form (bench/agent tasks): closed,
/// outward parts; at least `parts` of them; at most `max_tris`; lowest
/// point at 0 (±0.005 m); height and the larger / smaller horizontal size
/// in ranges. The default of every kind meets the rules a prompt for it
/// would set.
#[test]
fn defaults_pass_scorer_rules() {
    use AssetKind::*;
    type Range = (f32, f32);
    let rules: [(AssetKind, usize, usize, Range, Range, Range); 21] = [
        (Chair, 5, 5000, (0.8, 1.1), (0.38, 0.65), (0.38, 0.65)),
        (Table, 5, 5000, (0.65, 0.85), (1.2, 2.0), (0.7, 1.1)),
        (Barrel, 3, 6000, (0.75, 1.05), (0.5, 0.75), (0.5, 0.75)),
        (Crate, 5, 5000, (0.4, 1.0), (0.4, 1.0), (0.4, 1.0)),
        (House, 5, 5000, (3.0, 8.0), (4.0, 10.0), (3.0, 8.0)),
        (Fence, 10, 5000, (0.8, 1.3), (2.0, 4.0), (0.04, 0.2)),
        (LampPost, 3, 6000, (2.5, 4.0), (0.3, 0.8), (0.3, 0.8)),
        (
            PotionBottle,
            3,
            6000,
            (0.1, 0.3),
            (0.06, 0.15),
            (0.06, 0.15),
        ),
        (Sword, 3, 5000, (0.8, 1.3), (0.15, 0.35), (0.02, 0.1)),
        (Axe, 2, 5000, (0.5, 1.0), (0.2, 0.45), (0.02, 0.1)),
        (Shield, 2, 6000, (0.5, 0.9), (0.5, 0.9), (0.04, 0.15)),
        (Stool, 4, 5000, (0.35, 0.8), (0.25, 0.5), (0.25, 0.5)),
        (Staircase, 5, 5000, (2.0, 4.0), (2.0, 5.0), (0.6, 1.5)),
        (Bridge, 8, 5000, (1.0, 2.5), (3.0, 8.0), (1.0, 2.5)),
        (Tree, 3, 5000, (3.0, 6.0), (1.5, 4.0), (1.5, 4.0)),
        (Rock, 1, 2000, (0.3, 1.0), (0.6, 1.4), (0.5, 1.2)),
        (TreasureChest, 5, 5000, (0.4, 0.8), (0.6, 1.1), (0.4, 0.7)),
        (Lantern, 5, 5000, (0.25, 0.5), (0.15, 0.3), (0.15, 0.3)),
        (Boat, 5, 5000, (0.4, 1.0), (2.5, 4.5), (1.0, 1.8)),
        (MarketStall, 8, 5000, (2.0, 2.8), (1.8, 3.0), (1.2, 2.2)),
        (Well, 6, 5000, (1.8, 2.8), (1.2, 2.0), (1.2, 2.0)),
    ];
    for (k, parts, max_tris, height, larger, smaller) in rules {
        let o = asset(k, &AssetParams::default()).unwrap();
        check(&o);
        let (lo, hi) = bbox(&o.mesh);
        let (a, c) = (hi[0] - lo[0], hi[2] - lo[2]);
        let inr = |v: f32, r: Range| v >= r.0 && v <= r.1;
        assert!(o.shells >= parts, "{k:?}: {} parts", o.shells);
        assert!(tris(&o) <= max_tris, "{k:?}: {} tris", tris(&o));
        assert!(lo[1].abs() <= 0.005, "{k:?}: ground {}", lo[1]);
        assert!(
            inr(hi[1] - lo[1], height),
            "{k:?}: height {}",
            hi[1] - lo[1]
        );
        assert!(inr(a.max(c), larger), "{k:?}: larger {}", a.max(c));
        assert!(inr(a.min(c), smaller), "{k:?}: smaller {}", a.min(c));
    }
}

#[test]
fn every_kind_fits_its_default_size() {
    for kind in AssetKind::ALL {
        let p = AssetParams::default();
        let o = asset(kind, &p).unwrap();
        fits(kind, &p, &o);
    }
}

/// Sizes from 1 cm to 10 km and every aspect up to 1000, each with the
/// kinds' parameter extremes, at the origin and (default and 10 km sizes)
/// far from it: closed, outward, no shared vertices between parts, no
/// zero-area faces, and it fits.
#[test]
fn sweep_sizes_and_parameters() {
    use AssetKind::*;
    let d = AssetParams::default();
    let v = |f: &dyn Fn(&mut AssetParams)| {
        let mut p = d.clone();
        f(&mut p);
        p
    };
    let variants: Vec<(AssetKind, Vec<AssetParams>)> = vec![
        (
            Fence,
            vec![
                d.clone(),
                v(&|p| p.panels = Some(1)),
                v(&|p| {
                    p.panels = Some(32);
                    p.pickets = Some(16)
                }),
                v(&|p| p.pickets = Some(0)),
            ],
        ),
        (
            LampPost,
            vec![
                d.clone(),
                v(&|p| p.segments = Some(6)),
                v(&|p| p.segments = Some(7)),
            ],
        ),
        (
            PotionBottle,
            vec![
                d.clone(),
                v(&|p| p.fill = Some(0.0)),
                v(&|p| p.fill = Some(0.05)),
                v(&|p| {
                    p.fill = Some(1.0);
                    p.segments = Some(6)
                }),
            ],
        ),
        (Sword, vec![d.clone(), v(&|p| p.segments = Some(6))]),
        (Axe, vec![d.clone(), v(&|p| p.double = Some(true))]),
        (
            Shield,
            vec![
                d.clone(),
                v(&|p| p.segments = Some(7)),
                v(&|p| p.shape = Some(AssetShape::Heater)),
                v(&|p| p.shape = Some(AssetShape::Rect)),
            ],
        ),
        (
            Stool,
            vec![
                d.clone(),
                v(&|p| p.legs = Some(4)),
                v(&|p| {
                    p.legs = Some(6);
                    p.segments = Some(6)
                }),
                v(&|p| {
                    p.legs = Some(4);
                    p.shape = Some(AssetShape::Rect)
                }),
                v(&|p| {
                    p.legs = Some(5);
                    p.shape = Some(AssetShape::Rect);
                    p.rungs = Some(false)
                }),
            ],
        ),
        (
            Staircase,
            vec![
                d.clone(),
                v(&|p| p.steps = Some(2)),
                v(&|p| p.steps = Some(64)),
                v(&|p| {
                    p.steps = Some(3);
                    p.rails = Some(false)
                }),
            ],
        ),
        (
            Bridge,
            vec![
                d.clone(),
                v(&|p| p.arch = Some(0.0)),
                v(&|p| p.arch = Some(0.8)),
                v(&|p| {
                    p.arch = Some(0.0);
                    p.rails = Some(false)
                }),
                v(&|p| {
                    p.arch = Some(0.8);
                    p.rails = Some(false)
                }),
            ],
        ),
    ];
    // The kinds of later rounds, and the texture-ready form (leaf cards,
    // tones) of every kind.
    let mut variants = variants;
    variants.extend([
        (Chair, vec![d.clone(), v(&|p| p.arms = Some(true))]),
        (
            Table,
            vec![d.clone(), v(&|p| p.shape = Some(AssetShape::Round))],
        ),
        (Barrel, vec![d.clone(), v(&|p| p.segments = Some(7))]),
        (Crate, vec![d.clone()]),
        (
            House,
            vec![d.clone(), v(&|p| p.roof = Some(RoofStyle::Hip))],
        ),
        (
            TreasureChest,
            vec![
                d.clone(),
                v(&|p| p.open = Some(75.0)),
                v(&|p| p.open = Some(110.0)),
            ],
        ),
        (Lantern, vec![d.clone()]),
        (Boat, vec![d.clone()]),
        (MarketStall, vec![d.clone(), v(&|p| p.seed = Some(9))]),
        (
            Well,
            vec![
                d.clone(),
                v(&|p| p.segments = Some(6)),
                v(&|p| p.seed = Some(9)),
            ],
        ),
        (
            Tree,
            vec![
                d.clone(),
                v(&|p| p.shape = Some(AssetShape::Cone)),
                v(&|p| p.shape = Some(AssetShape::Palm)),
            ],
        ),
        (Rock, vec![d.clone()]),
    ]);
    for (k, ps) in &mut variants {
        let mut more: Vec<AssetParams> = ps
            .iter()
            .map(|p| AssetParams {
                textured: true,
                ..p.clone()
            })
            .collect();
        if k.fields().contains(&"far") {
            let own = |p: &&AssetParams| *k != Tree || p.shape == Some(AssetShape::Palm);
            let far: Vec<AssetParams> = more
                .iter()
                .filter(own)
                .map(|p| AssetParams {
                    far: true,
                    ..p.clone()
                })
                .collect();
            more.extend(far);
        }
        ps.extend(more);
    }
    let sizes: [Option<[f32; 3]>; 9] = [
        None,
        Some([0.01, 0.01, 0.01]),
        Some([10_000.0, 10_000.0, 10_000.0]),
        Some([10.0, 0.01, 0.01]),
        Some([0.01, 10.0, 0.01]),
        Some([0.01, 0.01, 10.0]),
        Some([10.0, 10.0, 0.01]),
        Some([10.0, 0.01, 10.0]),
        Some([0.01, 10.0, 10.0]),
    ];
    let mut failed = Vec::new();
    for (k, ps) in &variants {
        for p in ps {
            for (si, size) in sizes.iter().enumerate() {
                // Far from the origin only where f32 can still tell the
                // parts' small offsets apart (1 cm parts 5 km out cannot).
                let far = size.is_none() || si == 2;
                let centers: &[[f32; 3]] = if far {
                    &[[0.0; 3], [5000.0, 0.0, -4000.0]]
                } else {
                    &[[0.0; 3]]
                };
                for &center in centers {
                    let p = AssetParams {
                        size: *size,
                        center,
                        ..p.clone()
                    };
                    let tag = format!("{k:?} size#{si} {p:?}");
                    let r = std::panic::catch_unwind(|| {
                        let o = match asset(*k, &p) {
                            Ok(o) => o,
                            // Too many fence parts for the length, or house
                            // windows for the wall, is an
                            // error that names the count.
                            Err(e)
                                if ["panels", "pickets", "windows"].contains(&e.field.as_str()) =>
                            {
                                assert!(!e.hint.is_empty());
                                return;
                            }
                            Err(e) => panic!("{tag}: {e}"),
                        };
                        check(&o);
                        no_zero_area_faces(&o, &tag);
                        // An open lid swings out of the closed chest's box.
                        if p.open.is_none() {
                            fits(*k, &p, &o);
                        }
                    });
                    if let Err(e) = r {
                        let msg = e
                            .downcast_ref::<String>()
                            .cloned()
                            .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                            .unwrap_or_default();
                        failed.push(format!("{tag}: {msg}"));
                    }
                }
            }
        }
    }
    assert!(
        failed.is_empty(),
        "{} failed:\n{}",
        failed.len(),
        failed.join("\n")
    );
}

/// The version for a distance costs at most a quarter (or 300 triangles),
/// has the model's parts and materials and nothing else, and its boxes and
/// posts are as large.
#[test]
fn far_versions_are_the_same_prop_for_a_quarter() {
    for kind in AssetKind::ALL {
        let p = AssetParams {
            textured: true,
            ..AssetParams::default()
        };
        // Of the trees only the palm has one.
        let p = AssetParams {
            shape: (kind == AssetKind::Tree).then_some(AssetShape::Palm),
            ..p
        };
        let far = AssetParams {
            far: true,
            ..p.clone()
        };
        if !kind.fields().contains(&"far") {
            assert_eq!(asset(kind, &far).unwrap_err().field, "far");
            continue;
        }
        let (a, b) = (asset(kind, &p).unwrap(), asset(kind, &far).unwrap());
        check(&b);
        fits(kind, &far, &b);
        no_zero_area_faces(&b, kind.name());
        let most = (tris(&a) / 4).max(300);
        println!(
            "{}: {} of {}, limit {most}",
            kind.name(),
            tris(&b),
            tris(&a)
        );
        assert!(tris(&b) <= most, "{kind:?}: {} of {most}", tris(&b));
        let sorted = |o: &AssetOutput| {
            let mut t = o.tags.clone();
            t.sort_unstable();
            t
        };
        assert_eq!(sorted(&a), sorted(&b), "{kind:?}");
        for m in &b.materials {
            assert!(a.materials.contains(m), "{kind:?}: {}", m.name);
        }
        // The house's only metal is on small parts of the door.
        let left_out: &[&str] = match kind {
            AssetKind::House => &["metal"],
            _ => &[],
        };
        let gone = a.materials.iter().filter(|m| !b.materials.contains(m));
        let gone: Vec<&str> = gone.map(|m| m.name).collect();
        assert_eq!(gone, left_out, "{kind:?}");
    }
}

#[test]
fn new_kinds_are_deterministic_and_turn() {
    for kind in AssetKind::ALL {
        let p = AssetParams {
            rotate_deg: 90.0,
            center: [1.0, 2.0, 3.0],
            ..AssetParams::default()
        };
        let a = asset(kind, &p).unwrap();
        let b = asset(kind, &p).unwrap();
        let pa: Vec<_> = a.mesh.vertices().map(|v| a.mesh.position(v)).collect();
        let pb: Vec<_> = b.mesh.vertices().map(|v| b.mesh.position(v)).collect();
        assert_eq!(pa, pb, "{kind:?}");
        check(&a);
        let (lo, _) = bbox(&a.mesh);
        assert!((lo[1] - 2.0).abs() < 1e-4, "{kind:?}");
    }
}

#[test]
fn new_kind_errors_name_the_field() {
    use AssetKind::*;
    let d = AssetParams::default();
    let e = |k, f: &dyn Fn(&mut AssetParams)| {
        let mut p = d.clone();
        f(&mut p);
        asset(k, &p).unwrap_err().field
    };
    assert_eq!(e(Fence, &|p| p.panels = Some(0)), "panels");
    assert_eq!(e(Fence, &|p| p.panels = Some(33)), "panels");
    assert_eq!(e(Fence, &|p| p.pickets = Some(17)), "pickets");
    assert_eq!(e(Fence, &|p| p.segments = Some(8)), "segments");
    assert_eq!(e(PotionBottle, &|p| p.fill = Some(0.01)), "fill");
    assert_eq!(e(PotionBottle, &|p| p.fill = Some(1.5)), "fill");
    assert_eq!(e(PotionBottle, &|p| p.fill = Some(f32::NAN)), "fill");
    assert_eq!(e(Axe, &|p| p.segments = Some(8)), "segments");
    assert_eq!(e(Sword, &|p| p.double = Some(true)), "double");
    assert_eq!(e(Stool, &|p| p.legs = Some(2)), "legs");
    assert_eq!(e(Stool, &|p| p.legs = Some(7)), "legs");
    assert_eq!(e(Stool, &|p| p.shape = Some(AssetShape::Heater)), "shape");
    assert_eq!(e(Table, &|p| p.shape = Some(AssetShape::Heater)), "shape");
    assert_eq!(e(Chair, &|p| p.legs = Some(4)), "legs");
    assert_eq!(e(Staircase, &|p| p.steps = Some(1)), "steps");
    assert_eq!(e(Staircase, &|p| p.steps = Some(65)), "steps");
    assert_eq!(e(Staircase, &|p| p.arch = Some(0.2)), "arch");
    assert_eq!(e(Bridge, &|p| p.arch = Some(0.9)), "arch");
    assert_eq!(e(Bridge, &|p| p.arch = Some(-0.1)), "arch");
    assert_eq!(e(Bridge, &|p| p.steps = Some(4)), "steps");
    assert_eq!(e(Shield, &|p| p.fill = Some(0.5)), "fill");
    assert_eq!(e(TreasureChest, &|p| p.open = Some(111.0)), "open");
    assert_eq!(e(TreasureChest, &|p| p.open = Some(f32::NAN)), "open");
    assert_eq!(e(Crate, &|p| p.open = Some(10.0)), "open");
    assert_eq!(e(Lantern, &|p| p.segments = Some(8)), "segments");
    assert_eq!(e(Boat, &|p| p.seed = Some(1)), "seed");
    assert_eq!(e(Table, &|p| p.shape = Some(AssetShape::Palm)), "shape");
}

#[test]
fn new_kinds_stay_small() {
    let big = [
        (
            AssetKind::Fence,
            AssetParams {
                panels: Some(32),
                pickets: Some(16),
                ..AssetParams::default()
            },
        ),
        (
            AssetKind::Staircase,
            AssetParams {
                steps: Some(64),
                ..AssetParams::default()
            },
        ),
        (
            AssetKind::Bridge,
            AssetParams {
                size: Some([200.0, 2.0, 2.0]),
                ..AssetParams::default()
            },
        ),
        (
            AssetKind::PotionBottle,
            AssetParams {
                segments: Some(128),
                ..AssetParams::default()
            },
        ),
    ];
    for (k, p) in big {
        let f = predict_asset_faces(k, &p).unwrap();
        assert!(f < 12_000, "{k:?}: {f}");
    }
}

/// Every mix of house fields stays inside a prop's 5,000 triangles.
#[test]
fn houses_stay_under_the_prop_budget() {
    use RoofStyle::*;
    let mut over = Vec::new();
    for floors in 1..=4 {
        for windows in 0..=8 {
            for roof in [Gable, Hip, Flat] {
                for w in [6.0, 14.0, 24.0] {
                    let p = AssetParams {
                        floors: Some(floors),
                        windows: Some(windows),
                        roof: Some(roof),
                        size: Some([w, 3.0 + 2.7 * floors as f32, 5.0]),
                        textured: true,
                        ..AssetParams::default()
                    };
                    // Too many windows for the wall is an error, not a house.
                    let Ok(o) = asset(AssetKind::House, &p) else {
                        continue;
                    };
                    let m = &o.mesh;
                    let t: usize = m.faces().map(|f| m.face_halfedges(f).count() - 2).sum();
                    if t > 5000 {
                        over.push((floors, windows, roof, w, t));
                    }
                }
            }
        }
    }
    assert!(over.is_empty(), "{over:?}");
}

/// The flat look keeps the material names and colours from before textures.
#[test]
fn the_flat_look_keeps_its_materials() {
    let mats = |k| {
        let o = asset(k, &AssetParams::default()).unwrap();
        o.materials
            .iter()
            .map(|m| (m.name, m.color, m.emissive))
            .collect::<Vec<_>>()
    };
    let bottle = mats(AssetKind::PotionBottle);
    assert!(bottle.contains(&("bottle_glass", [0.75, 0.9, 0.95, 0.35], None)));
    let glow = Some([0.25, 0.02, 0.3]);
    assert!(bottle.contains(&("potion", [0.6, 0.08, 0.7, 1.0], glow)));
    let glow = Some([1.0, 0.75, 0.4]);
    assert!(mats(AssetKind::LampPost).contains(&("lamp_light", [1.0, 0.85, 0.55, 1.0], glow)));
    for k in [AssetKind::Sword, AssetKind::Axe] {
        let m = mats(k);
        assert!(m.iter().any(|x| x.0 == "metal") && m.iter().all(|x| x.0 != "steel"));
    }
    assert!(mats(AssetKind::House).iter().all(|m| m.0 != "brick"));
}

#[test]
fn tree_and_rock_parts_follow_their_fields() {
    use AssetKind::*;
    let d = AssetParams::default();
    let o = |k, f: &dyn Fn(&mut AssetParams)| {
        let mut p = d.clone();
        f(&mut p);
        asset(k, &p).unwrap()
    };
    let palm = o(Tree, &|p| p.shape = Some(AssetShape::Palm));
    assert_eq!(palm.tags, ["trunk", "leaves", "coconuts"]);
    let pine = o(Tree, &|p| p.shape = Some(AssetShape::Cone));
    assert_eq!(
        (pine.shells, pine.tags.clone()),
        (5, vec!["trunk", "leaves"])
    );
    let one = o(Tree, &|p| p.crowns = Some(1));
    assert_eq!((one.shells, one.tags.clone()), (2, vec!["trunk", "leaves"]));
    assert_eq!(o(Tree, &|p| p.crowns = Some(8)).shells, 16);
    assert_eq!(o(Rock, &|p| p.pieces = Some(5)).shells, 5);
    // The seed changes the shape, not the parts or the size.
    let a = o(Tree, &|p| p.seed = Some(1));
    let b = o(Tree, &|p| p.seed = Some(2));
    assert_eq!(a.shells, b.shells);
    assert_ne!(
        a.mesh
            .vertices()
            .map(|v| a.mesh.position(v))
            .collect::<Vec<_>>(),
        b.mesh
            .vertices()
            .map(|v| b.mesh.position(v))
            .collect::<Vec<_>>()
    );
    let e = |k, f: &dyn Fn(&mut AssetParams)| {
        let mut p = d.clone();
        f(&mut p);
        asset(k, &p).unwrap_err().field
    };
    assert_eq!(e(Tree, &|p| p.crowns = Some(0)), "crowns");
    assert_eq!(e(Tree, &|p| p.crowns = Some(9)), "crowns");
    assert_eq!(e(Tree, &|p| p.shape = Some(AssetShape::Rect)), "shape");
    assert_eq!(e(Rock, &|p| p.pieces = Some(7)), "pieces");
    assert_eq!(e(Rock, &|p| p.crowns = Some(2)), "crowns");
    assert_eq!(e(Shield, &|p| p.shape = Some(AssetShape::Cone)), "shape");
    assert_eq!(e(Table, &|p| p.seed = Some(3)), "seed");
}

/// A hair more or less than the default size does not add or drop a part.
#[test]
fn staircase_parts_are_steady_about_the_default() {
    let k = AssetKind::Staircase;
    let parts = |far: bool, size: [f32; 3]| {
        let p = AssetParams {
            far,
            size: Some(size),
            ..AssetParams::default()
        };
        asset(k, &p).unwrap().shells
    };
    let size = k.default_size();
    for (far, n) in [(false, 67), (true, 42)] {
        assert_eq!(parts(far, size), n);
        for by in [0.999, 0.999_999, 1.000_001, 1.001] {
            assert_eq!(parts(far, size.map(|x| x * by)), n, "far {far}: all x {by}");
            for i in 0..3 {
                let mut s = size;
                s[i] *= by;
                assert_eq!(parts(far, s), n, "far {far}: axis {i} x {by}");
            }
        }
    }
}

/// 64 seeds of every tree and rock variant at several sizes: closed,
/// outward, no shared vertices, no zero-area faces, fills the size. Rock
/// faces all face away from the point their stone was built around, so none is
/// folded over; far rocks too, from a quarter of the triangles.
#[test]
fn seeds_sweep_tree_and_rock() {
    use AssetKind::*;
    let mut failed = Vec::new();
    // Kind, shape, crowns, pieces.
    type Variant = (AssetKind, Option<AssetShape>, Option<u32>, Option<u32>);
    let variants: [Variant; 10] = [
        (Tree, None, None, None),
        (Tree, None, Some(8), None),
        (Tree, Some(AssetShape::Cone), Some(1), None),
        (Tree, Some(AssetShape::Cone), Some(8), None),
        (Tree, Some(AssetShape::Palm), Some(1), None),
        (Tree, Some(AssetShape::Palm), Some(8), None),
        (Rock, None, None, Some(1)),
        (Rock, None, None, Some(6)),
        // These two far.
        (Rock, None, None, Some(1)),
        (Rock, None, None, Some(6)),
    ];
    let sizes = [
        None,
        Some([0.01, 0.01, 0.01]),
        Some([10_000.0, 5_000.0, 20.0]),
        Some([0.5, 10.0, 0.5]),
    ];
    for (vi, (k, shape, crowns, pieces)) in variants.into_iter().enumerate() {
        let far = vi >= 8;
        for seed in 0..64u32 {
            for (si, size) in sizes.iter().enumerate() {
                let p = AssetParams {
                    shape,
                    crowns,
                    pieces,
                    seed: Some(seed),
                    size: *size,
                    textured: seed % 2 == 1,
                    far,
                    ..AssetParams::default()
                };
                let tag = format!(
                    "{k:?} {shape:?} {crowns:?} {pieces:?} far {far} seed {seed} size#{si}"
                );
                let r = std::panic::catch_unwind(|| {
                    EYES.with_borrow_mut(Vec::clear);
                    let o = asset(k, &p).unwrap();
                    let eyes = EYES.take();
                    check(&o);
                    no_zero_area_faces(&o, &tag);
                    fits(k, &p, &o);
                    if far {
                        let near = AssetParams {
                            far: false,
                            ..p.clone()
                        };
                        let most = (tris(&asset(k, &near).unwrap()) / 4).max(300);
                        assert!(tris(&o) <= most, "{tag}: {} of {most}", tris(&o));
                    }
                    if k == Rock {
                        let m = &o.mesh;
                        let mut shells = m.shells();
                        // In the order they were built.
                        shells.sort_by_key(|s| s.iter().map(|f| f.index()).min());
                        assert_eq!(shells.len(), eyes.len(), "{tag}");
                        let height = size.unwrap_or(k.default_size())[1];
                        let top = eyes.iter().fold(0.0f32, |a, e| a.max(e[1]));
                        for (s, eye) in shells.iter().zip(&eyes) {
                            // The middle of the underside is the stone's last
                            // vertex; the eye is over it.
                            let all = s.iter().flat_map(|&f| m.face_vertices(f));
                            let foot = all.max_by_key(|v| v.index()).unwrap();
                            let mut c = m.position(foot).map(f64::from);
                            assert_eq!(c[1], 0.0, "{tag}");
                            c[1] = f64::from(eye[0]) * f64::from(height) / f64::from(top);
                            for &f in s {
                                let q = m.face_centroid(f);
                                let nn = m.face_normal(f);
                                let dot: f64 =
                                    (0..3).map(|i| (q[i] as f64 - c[i]) * nn[i] as f64).sum();
                                assert!(dot > 0.0, "{tag}: face {f:?} folds inward");
                            }
                        }
                    }
                });
                if let Err(e) = r {
                    let msg = e
                        .downcast_ref::<String>()
                        .cloned()
                        .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                        .unwrap_or_default();
                    failed.push(format!("{tag}: {msg}"));
                }
            }
        }
    }
    assert!(
        failed.is_empty(),
        "{} failed:\n{}",
        failed.len(),
        failed.join("\n")
    );
}

/// The lid turns about its hinge line and nothing else moves; the size is
/// the closed chest's.
#[test]
fn chest_lid_turns_on_its_hinge() {
    let at = |deg: Option<f32>| {
        asset(
            AssetKind::TreasureChest,
            &AssetParams {
                open: deg,
                ..AssetParams::default()
            },
        )
        .unwrap()
    };
    let (a, b) = (at(None), at(Some(90.0)));
    let [_, h, d] = AssetKind::TreasureChest.default_size();
    let lid = a.tags.iter().position(|t| *t == "lid").unwrap();
    let mut on_lid = vec![false; a.mesh.num_vertices()];
    for (i, f) in a.mesh.faces().enumerate() {
        if a.face_tags[i] >> lid & 1 == 1 {
            for v in a.mesh.face_vertices(f) {
                on_lid[v.index()] = true;
            }
        }
    }
    assert!(on_lid.iter().any(|&x| x) && on_lid.iter().any(|&x| !x));
    let (hy, hz) = (0.56 * h, -0.5 * d);
    for v in a.mesh.vertices() {
        let (p, q) = (a.mesh.position(v), b.mesh.position(v));
        let want = if on_lid[v.index()] {
            // A quarter turn back about the line y = hy, z = hz.
            [p[0], hy + (p[2] - hz), hz - (p[1] - hy)]
        } else {
            p
        };
        for k in 0..3 {
            assert!((q[k] - want[k]).abs() < 1e-5, "{p:?}: {q:?} vs {want:?}");
        }
    }
}

/// Texture-ready assets carry vertex colours in 0..=1 and unit normals;
/// plain ones carry neither.
#[test]
fn textured_form_has_tones_and_plain_does_not() {
    use crate::attr::AttrDomain;
    for kind in AssetKind::ALL {
        let plain = asset(kind, &AssetParams::default()).unwrap();
        let rich = asset(
            kind,
            &AssetParams {
                textured: true,
                ..AssetParams::default()
            },
        )
        .unwrap();
        assert!(
            plain.mesh.attr(AttrDomain::Corner, "color0").is_none(),
            "{kind:?}"
        );
        let c = rich.mesh.attr(AttrDomain::Corner, "color0").unwrap();
        let c = c.as_vec4().unwrap();
        assert!(
            c.iter().flatten().all(|x| (0.0..=1.0).contains(x)),
            "{kind:?}"
        );
        assert_eq!(plain.tags, rich.tags, "{kind:?}");
        assert!(tris(&rich) <= 5000, "{kind:?}: {}", tris(&rich));
    }
}
