use super::*;
use crate::ops::{extrude_faces, loop_cut};

pub(crate) fn mechanical() -> Mesh {
    let mut m = Mesh::cube(2.0);
    for axis in 0..3 {
        let e = m
            .edges()
            .find(|&e| {
                let (a, b) = m.edge_vertices(e);
                let (p, q) = (m.position(a), m.position(b));
                (0..3).all(|k| (k == axis) == ((p[k] - q[k]).abs() > 1e-6))
            })
            .unwrap();
        loop_cut(&mut m, e, 2, 0.5).unwrap();
    }
    let find = |m: &Mesh, c: [f32; 3]| -> FaceId {
        m.faces()
            .min_by(|&a, &b| {
                let d = |f| {
                    let p = m.face_centroid(f);
                    (0..3).map(|k| (p[k] - c[k]).powi(2)).sum::<f32>()
                };
                d(a).total_cmp(&d(b))
            })
            .unwrap()
    };
    let top = find(&m, [0.0, 1.0, 0.0]);
    let r = extrude_faces(&mut m, &[top], 0.8).unwrap();
    extrude_faces(&mut m, &r.top_faces, 0.3).unwrap();
    let side = find(&m, [1.0, 0.0, 0.0]);
    extrude_faces(&mut m, &[side], 0.5).unwrap();
    let front = find(&m, [0.0, 0.0, 1.0]);
    extrude_faces(&mut m, &[front], -0.4).unwrap();
    m.compact();
    m
}

fn check(m: &Mesh, layer: &str) -> UvMetrics {
    m.validate().unwrap();
    let met = measure(m, layer).expect("layer");
    assert_eq!(met.flipped, 0, "{met:?}");
    assert_eq!(met.out_of_bounds, 0, "{met:?}");
    let uv = m
        .attr(AttrDomain::Corner, layer)
        .unwrap()
        .as_vec2()
        .unwrap();
    for f in m.faces() {
        for h in m.face_halfedges(f) {
            assert!(uv[h.index()].iter().all(|x| x.is_finite()));
        }
    }
    met
}

#[test]
fn sphere_unwraps_cleanly() {
    let mut m = Mesh::uv_sphere(1.0, 32, 16);
    m.discard_attr(AttrDomain::Corner, "uv0");
    let r = unwrap(&mut m, &UnwrapOptions::default()).unwrap();
    let met = check(&m, "uv0");
    assert_eq!(r.flipped, 0);
    assert_eq!(r.charts, met.charts);
    assert!(met.l2_stretch < 1.02, "{met:?}");
    assert!(met.pack_efficiency > 0.4, "{met:?}");
    assert!(met.overlap < 1e-3, "{met:?}");
    assert!(r.charts < 20, "{r:?}");
}

#[test]
fn mechanical_part_is_isometric() {
    let mut m = mechanical();
    let r = unwrap(&mut m, &UnwrapOptions::default()).unwrap();
    let met = check(&m, "uv0");
    assert!(met.max_stretch < 1.01, "{met:?} {r:?}");
    assert!(met.overlap < 1e-3);
}

#[test]
fn conformal_mode_and_named_layer() {
    let mut m = Mesh::cylinder(0.5, 2.0, 24, true);
    let opts = UnwrapOptions {
        layer: "uv1".into(),
        flatten: Flatten::Conformal,
        rotation: PackRotation::Ninety,
        margin: 0.02,
        ..Default::default()
    };
    unwrap(&mut m, &opts).unwrap();
    let met = check(&m, "uv1");
    assert!(met.angle_distortion_deg < 2.0, "{met:?}");
    assert!(met.l2_stretch < 1.05, "{met:?}");
    // The original uv0 is untouched.
    assert!(m.attr(AttrDomain::Corner, "uv0").is_some());
}

#[test]
fn seams_mode_respects_seams_and_splits_closed_shells() {
    // A closed cube with no seams: charts must still be disks.
    let mut m = Mesh::cube(1.0);
    let opts = UnwrapOptions {
        charts: ChartMode::Seams,
        ..Default::default()
    };
    let r = unwrap(&mut m, &opts).unwrap();
    check(&m, "uv0");
    assert!(r.splits + r.topology_cuts > 0);
    // Seams given on every edge: six charts, one per face.
    let mut m = Mesh::cube(1.0);
    let seams: Vec<EdgeId> = m.edges().collect();
    let opts = UnwrapOptions {
        charts: ChartMode::Seams,
        seams,
        ..Default::default()
    };
    let r = unwrap(&mut m, &opts).unwrap();
    let met = check(&m, "uv0");
    assert_eq!(r.charts, 6);
    assert_eq!(met.charts, 6);
    assert!(met.max_stretch < 1.001);
}

#[test]
fn keep_existing_seams() {
    // The primitive sphere's UVs have seams; keeping them, every old seam
    // edge must still be a seam.
    let mut m = Mesh::uv_sphere(1.0, 16, 8);
    let old = seams_from_layer(&m, "uv0");
    assert!(!old.is_empty());
    let opts = UnwrapOptions {
        keep_existing_seams: true,
        ..Default::default()
    };
    unwrap(&mut m, &opts).unwrap();
    check(&m, "uv0");
    let new = seams_from_layer(&m, "uv0");
    for e in old {
        assert!(new.contains(&e), "seam {e:?} lost");
    }
}

#[cfg(feature = "gltf")]
#[test]
fn glb_export_splits_at_seams() {
    use crate::io::gltf::{export_glb, import_with, ImportOptions};
    let mut m = mechanical();
    let r = unwrap(&mut m, &UnwrapOptions::default()).unwrap();
    assert!(r.seam_edges > 0);
    let glb = export_glb(&crate::Scene::from_mesh("m", m.clone())).unwrap();
    let (s, _) = import_with(&glb, &ImportOptions { weld: false }, None).unwrap();
    let back = &s.objects[0].mesh;
    assert!(back.num_vertices() > m.num_vertices());
    // UVs survive the round trip.
    let a = measure(&m, "uv0").unwrap();
    let b = measure(back, "uv0").unwrap();
    assert_eq!(a.charts, b.charts);
    assert!((a.pack_efficiency - b.pack_efficiency).abs() < 1e-4);
}

#[test]
fn margin_is_respected_between_charts() {
    let mut m = mechanical();
    let margin = 0.02;
    unwrap(
        &mut m,
        &UnwrapOptions {
            margin,
            ..Default::default()
        },
    )
    .unwrap();
    let margin = margin as f64;
    let (gap, border) = chart_gaps(&m, "uv0");
    assert!(gap > margin * 0.999, "charts are {gap} apart");
    assert!(
        border >= margin * 0.999,
        "a chart is {border} from the border"
    );
}

/// The smallest UV distance between two charts, and between a chart and
/// the border of the unit square.
pub(super) fn chart_gaps(m: &Mesh, layer: &str) -> (f64, f64) {
    // Per-chart UV bounding boxes can overlap for concave charts, so check
    // vertex-to-triangle distances between different charts instead.
    let uv = m
        .attr(AttrDomain::Corner, layer)
        .unwrap()
        .as_vec2()
        .unwrap()
        .to_vec();
    let mut parent: Vec<u32> = (0..m.face_slots() as u32).collect();
    for e in m.edges() {
        let h = e.halfedge(0);
        let t = h.twin();
        if let (Some(f), Some(g)) = (m.face(h), m.face(t)) {
            if uv[h.index()] == uv[m.next(t).index()] && uv[m.next(h).index()] == uv[t.index()] {
                metrics::uf_union(&mut parent, f.raw(), g.raw());
            }
        }
    }
    let tris = m.triangulate();
    let chart: Vec<u32> = tris
        .iter()
        .map(|t| metrics::uf_find(&mut parent, m.face(t[0]).unwrap().raw()))
        .collect();
    let pts: Vec<([f64; 2], u32)> = tris
        .iter()
        .zip(&chart)
        .flat_map(|(t, &c)| t.map(|h| ([uv[h.index()][0] as f64, uv[h.index()][1] as f64], c)))
        .collect();
    let mut gap = f64::INFINITY;
    for (t, &c) in tris.iter().zip(&chart) {
        let q = t.map(|h| [uv[h.index()][0] as f64, uv[h.index()][1] as f64]);
        for (p, pc) in &pts {
            if *pc != c {
                gap = gap.min(point_tri_dist(*p, q));
            }
        }
    }
    let border = pts
        .iter()
        .flat_map(|(p, _)| [p[0], p[1], 1.0 - p[0], 1.0 - p[1]])
        .fold(f64::INFINITY, f64::min);
    (gap, border)
}

/// `n` separate triangles of mixed size and orientation in 3D: one chart
/// each, like the fuzz input that found the wide-margin slowdown.
fn triangle_soup(n: usize, seed: u64) -> Mesh {
    let mut s = seed;
    let mut rnd = move || {
        s = s
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (s >> 33) as f32 / (1u64 << 31) as f32
    };
    let mut pos = Vec::new();
    let mut faces = Vec::new();
    for i in 0..n as u32 {
        let c = [4.0 * rnd(), 4.0 * rnd(), 4.0 * rnd()];
        let r = 0.05 + 0.3 * rnd();
        for _ in 0..3 {
            pos.push([
                c[0] + r * (rnd() - 0.5),
                c[1] + r * (rnd() - 0.5),
                c[2] + r * (rnd() - 0.5),
            ]);
        }
        faces.push([3 * i, 3 * i + 1, 3 * i + 2]);
    }
    Mesh::from_polygons(&pos, &faces).unwrap()
}

/// The margin a "margin reduced" warning reports.
fn reduced_margin(r: &UnwrapReport) -> Option<f64> {
    r.warnings.iter().find_map(|w| {
        let rest = w.split("packed with margin ").nth(1)?;
        rest.split_whitespace().next()?.parse().ok()
    })
}

#[test]
fn wide_margins_are_fast_and_kept() {
    // Found by fuzzing: 152 one-face charts at margin 0.15 took 24 s in
    // release. Every margin the API accepts must finish quickly, keep the
    // margin it reports, and warn when it had to lower it.
    let base = triangle_soup(152, 7);
    let limit = pack::max_margin(152);
    for charts in [ChartMode::Auto, ChartMode::Project] {
        for margin in [0.05f32, 0.07, 0.1, 0.15, 0.2] {
            let mut m = base.clone();
            let t = std::time::Instant::now();
            let r = unwrap(
                &mut m,
                &UnwrapOptions {
                    charts,
                    margin,
                    ..Default::default()
                },
            )
            .unwrap();
            let secs = t.elapsed().as_secs_f64();
            // Generous: well under 0.1 s on one core in release.
            #[cfg(not(debug_assertions))]
            assert!(secs < 3.0, "{charts:?} margin {margin}: {secs:.2} s");
            #[cfg(debug_assertions)]
            let _ = secs;
            assert_eq!(r.charts, 152);
            check(&m, "uv0");
            let kept = match reduced_margin(&r) {
                Some(k) => {
                    assert!(k < margin as f64);
                    k
                }
                None => {
                    assert!(
                        (margin as f64) < limit,
                        "margin {margin} not reduced: {r:?}"
                    );
                    margin as f64
                }
            };
            let (gap, border) = chart_gaps(&m, "uv0");
            // (The warning floors to 4 decimals: never above the kept one.)
            let tol = 0.999 * kept;
            assert!(
                gap >= tol && border >= tol,
                "{charts:?} margin {margin}: kept {kept}, gaps {gap} {border}"
            );
            assert!(r.pack_efficiency > 0.0);
        }
    }
}

#[test]
fn pack_fill_does_not_regress() {
    // Pack efficiency at ordinary margins (mesh, mode, margin, fill), the
    // default (standard) quality. Re-measured on branch perf-uv-seg: the
    // packer refines the base placement strategies for up to 64 charts and
    // tries more orders and widths for up to 8 (soup40, torus 0.005/0.02 and
    // cylinder higher than before; torus 0.05 0.2380 vs 0.2389), and
    // standard quality cuts edges sharper than 60 degrees, so the cube is 6
    // squares instead of nets (it was 0.6299 / 0.5569 / 0.3966).
    // perf-uv-small: the standard packer works on a 150k-texel floor
    // (was 250k) with the few-chart extras up to 5 charts; each value moved
    // by at most 1.1 points either way.
    let soup = triangle_soup(152, 7);
    let torus = || Mesh::torus(0.5, 0.15, 24, 12);
    let cylinder = || Mesh::cylinder(0.5, 1.0, 16, true);
    let cases: [(&str, Mesh, ChartMode, f32, f64); 13] = [
        ("soup152", soup.clone(), ChartMode::Auto, 0.005, 0.5064),
        ("soup152", soup.clone(), ChartMode::Auto, 0.02, 0.2374),
        ("soup152", soup.clone(), ChartMode::Project, 0.005, 0.3845),
        ("soup152", soup, ChartMode::Project, 0.02, 0.2294),
        (
            "soup40",
            triangle_soup(40, 3),
            ChartMode::Auto,
            0.05,
            0.1338,
        ),
        ("cube", Mesh::cube(1.0), ChartMode::Auto, 0.005, 0.6273),
        ("cube", Mesh::cube(1.0), ChartMode::Auto, 0.02, 0.5442),
        ("cube", Mesh::cube(1.0), ChartMode::Auto, 0.05, 0.3890),
        ("torus", torus(), ChartMode::Auto, 0.005, 0.4649),
        ("torus", torus(), ChartMode::Auto, 0.02, 0.3890),
        ("torus", torus(), ChartMode::Auto, 0.05, 0.2367),
        ("cylinder", cylinder(), ChartMode::Auto, 0.005, 0.8038),
        ("cylinder", cylinder(), ChartMode::Auto, 0.02, 0.6997),
    ];
    for (name, mut m, charts, margin, fill) in cases {
        let r = unwrap(
            &mut m,
            &UnwrapOptions {
                charts,
                margin,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            r.warnings.is_empty(),
            "{name} {charts:?} {margin}: {:?}",
            r.warnings
        );
        assert!(
            r.pack_efficiency >= fill - 1e-3,
            "{name} {charts:?} margin {margin}: fill {:.4}, was {fill}",
            r.pack_efficiency
        );
    }
}

fn point_tri_dist(p: [f64; 2], t: [[f64; 2]; 3]) -> f64 {
    let o = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    };
    let s = o(t[0], t[1], t[2]).signum();
    if s != 0.0 && (0..3).all(|k| o(t[k], t[(k + 1) % 3], p) * s >= 0.0) {
        return 0.0;
    }
    (0..3)
        .map(|k| {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            let d = [b[0] - a[0], b[1] - a[1]];
            let l2 = d[0] * d[0] + d[1] * d[1];
            let u = if l2 > 0.0 {
                (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / l2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let c = [a[0] + u * d[0] - p[0], a[1] + u * d[1] - p[1]];
            (c[0] * c[0] + c[1] * c[1]).sqrt()
        })
        .fold(f64::INFINITY, f64::min)
}

#[test]
fn rejects_bad_options() {
    let mut m = Mesh::cube(1.0);
    assert!(unwrap(
        &mut m,
        &UnwrapOptions {
            margin: 0.5,
            ..Default::default()
        }
    )
    .is_err());
    assert!(unwrap(
        &mut m,
        &UnwrapOptions {
            seams: vec![EdgeId::new(9999)],
            ..Default::default()
        }
    )
    .is_err());
    assert!(unwrap(
        &mut m,
        &UnwrapOptions {
            max_deviation_deg: 0.0,
            ..Default::default()
        }
    )
    .is_err());
}

#[test]
fn unwrap_preserves_unused_boundary_slots() {
    let mut m = Mesh::grid(3, 2, 1.0, 1.0);
    let sentinel = [-2.0, -3.0];
    m.add_attr(AttrDomain::Corner, "uv0", AttrKind::Vec2)
        .as_vec2_mut()
        .unwrap()
        .fill(sentinel);
    unwrap(&mut m, &UnwrapOptions::default()).unwrap();
    let uv = m
        .attr(AttrDomain::Corner, "uv0")
        .unwrap()
        .as_vec2()
        .unwrap();
    for h in m.halfedges() {
        assert_eq!(uv[h.index()] == sentinel, m.is_boundary_halfedge(h));
    }
}

#[test]
fn open_and_degenerate_inputs() {
    // Grid (open, planar), a single triangle, a mesh with a degenerate face,
    // and an empty mesh.
    let mut g = Mesh::grid(8, 4, 2.0, 1.0);
    let r = unwrap(&mut g, &UnwrapOptions::default()).unwrap();
    let met = check(&g, "uv0");
    assert_eq!(r.charts, 1);
    assert!(met.max_stretch < 1.001);
    let mut t =
        Mesh::from_triangles(&[[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], &[0, 1, 2]).unwrap();
    unwrap(&mut t, &UnwrapOptions::default()).unwrap();
    check(&t, "uv0");
    let p = [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [2.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
    ];
    let mut d = Mesh::from_triangles(&p, &[0, 1, 2, 0, 2, 3]).unwrap();
    unwrap(&mut d, &UnwrapOptions::default()).unwrap();
    check(&d, "uv0");
    let mut e = Mesh::new();
    let r = unwrap(&mut e, &UnwrapOptions::default()).unwrap();
    assert_eq!(r.charts, 0);
}

#[test]
fn deterministic() {
    let mut a = Mesh::uv_sphere(1.0, 24, 12);
    let mut b = a.clone();
    unwrap(&mut a, &UnwrapOptions::default()).unwrap();
    unwrap(&mut b, &UnwrapOptions::default()).unwrap();
    assert_eq!(
        a.attr(AttrDomain::Corner, "uv0"),
        b.attr(AttrDomain::Corner, "uv0")
    );
}

fn project_opts() -> UnwrapOptions {
    UnwrapOptions {
        charts: ChartMode::Project,
        ..Default::default()
    }
}

#[test]
fn project_sphere_bounded_stretch() {
    let mut m = Mesh::uv_sphere(1.0, 64, 32);
    m.discard_attr(AttrDomain::Corner, "uv0");
    let r = unwrap(&mut m, &project_opts()).unwrap();
    let met = check(&m, "uv0");
    assert_eq!(r.charts, met.charts);
    // Every face within about 33 degrees (+ peel cap) of its direction.
    assert!(met.max_stretch < 1.3, "{met:?}");
    assert!(met.l2_stretch < 1.01, "{met:?}");
    assert!(met.overlap < 1e-3, "{met:?}");
    assert!(met.pack_efficiency > 0.45, "{met:?}");
    assert!((8..64).contains(&r.charts), "{r:?}");
    // A smaller angle limit gives more charts and less stretch.
    let mut m2 = Mesh::uv_sphere(1.0, 64, 32);
    let r2 = unwrap(
        &mut m2,
        &UnwrapOptions {
            angle_limit_deg: 30.0,
            ..project_opts()
        },
    )
    .unwrap();
    let met2 = check(&m2, "uv0");
    assert!(r2.charts > r.charts, "{r2:?} {r:?}");
    assert!(met2.max_stretch < met.max_stretch, "{met2:?}");
}

#[test]
fn project_mechanical_part_is_isometric() {
    let mut m = mechanical();
    let r = unwrap(&mut m, &project_opts()).unwrap();
    let met = check(&m, "uv0");
    assert!(met.max_stretch < 1.0001, "{met:?} {r:?}");
    assert!(met.overlap < 1e-3);
    assert_eq!(r.splits, 0);
}

#[test]
fn project_respects_seams_and_is_deterministic() {
    let mut a = Mesh::grid(8, 8, 1.0, 1.0);
    let e: Vec<EdgeId> = a
        .edges()
        .filter(|&e| {
            let (p, q) = a.edge_vertices(e);
            let (p, q) = (a.position(p), a.position(q));
            (p[0] - 0.0).abs() < 1e-6 && (q[0] - 0.0).abs() < 1e-6 && !a.is_boundary_edge(e)
        })
        .collect();
    assert!(!e.is_empty());
    let o = UnwrapOptions {
        seams: e,
        ..project_opts()
    };
    let mut b = a.clone();
    let r = unwrap(&mut a, &o).unwrap();
    unwrap(&mut b, &o).unwrap();
    assert_eq!(r.charts, 2, "{r:?}");
    let met = check(&a, "uv0");
    assert!(met.max_stretch < 1.0001);
    assert_eq!(
        a.attr(AttrDomain::Corner, "uv0"),
        b.attr(AttrDomain::Corner, "uv0")
    );
}

#[test]
fn project_folding_chart_is_split() {
    // A ramp that winds round twice: every face faces up (one direction),
    // but the projection overlaps itself, so the chart must be split.
    let (n, turns) = (96u32, 2.0f32);
    let mut pos = Vec::new();
    for i in 0..=n {
        let a = turns * std::f32::consts::TAU * i as f32 / n as f32;
        let z = 0.02 * i as f32;
        for r in [0.5f32, 1.0] {
            pos.push([r * a.cos(), r * a.sin(), z]);
        }
    }
    let mut tri = Vec::new();
    for i in 0..n {
        let (a, b, c, d) = (2 * i, 2 * i + 1, 2 * i + 3, 2 * i + 2);
        tri.extend_from_slice(&[a, b, c, a, c, d]);
    }
    let mut m = Mesh::from_triangles(&pos, &tri).unwrap();
    let r = unwrap(&mut m, &project_opts()).unwrap();
    let met = check(&m, "uv0");
    assert!(r.splits > 0, "{r:?}");
    assert!(met.overlap < 1e-3, "{met:?}");
}

#[test]
fn project_rejects_bad_options() {
    let mut m = Mesh::cube(1.0);
    for o in [
        UnwrapOptions {
            angle_limit_deg: 0.0,
            ..project_opts()
        },
        UnwrapOptions {
            angle_limit_deg: 200.0,
            ..project_opts()
        },
        UnwrapOptions {
            area_weight: 1.5,
            ..project_opts()
        },
        UnwrapOptions {
            area_weight: f32::NAN,
            ..project_opts()
        },
    ] {
        assert!(matches!(unwrap(&mut m, &o), Err(UvError::InvalidOption(_))));
    }
}

/// Few charts and wide margins: the standard packer's extra placement
/// orders must not change in number when the raster is rebuilt at another
/// scale (coarsening, refinement, the degraded fallback). Regression: a
/// 32 x 16 sphere in seam mode at margin 0.2 indexed past the order list.
#[test]
fn few_charts_wide_margins_pack_without_panicking() {
    let meshes = [
        Mesh::uv_sphere(1.0, 32, 16),
        Mesh::cube(1.0),
        Mesh::cylinder(0.5, 1.0, 16, true),
        Mesh::torus(0.5, 0.15, 24, 12),
        Mesh::uv_sphere(0.5, 12, 6),
    ];
    for m0 in &meshes {
        for charts in [ChartMode::Auto, ChartMode::Seams] {
            for margin in [0.05f32, 0.1, 0.15, 0.2] {
                for quality in [UvQuality::Standard, UvQuality::High] {
                    let mut m = m0.clone();
                    let r = unwrap(
                        &mut m,
                        &UnwrapOptions {
                            charts,
                            margin,
                            quality,
                            ..Default::default()
                        },
                    )
                    .unwrap();
                    assert!(r.charts >= 1);
                    let q = measure(&m, &UnwrapOptions::default().layer).unwrap();
                    assert_eq!(q.out_of_bounds, 0, "{charts:?} {margin} {quality:?}");
                }
            }
        }
    }
}

/// A twisted pentagon (one face, a fuzz grid point set) that no flattening
/// keeps fold-free: the single-face fallback lays it out with a warning,
/// finite and inside the unit square. The uv_unwrap fuzz seed
/// `single-face-fallback` decodes to this face and these options.
#[test]
fn single_face_fallback_warns_and_stays_finite() {
    let g = |t: u8| -1.0 + 2.0 * t as f32 / 16.0;
    let pos: Vec<[f32; 3]> = [[13, 12, 14], [5, 8, 12], [5, 4, 0], [12, 14, 9], [1, 7, 10]]
        .iter()
        .map(|p| p.map(g))
        .collect();
    let mut m = Mesh::from_polygons(&pos, &[vec![0, 1, 2, 3, 4]]).unwrap();
    let o = UnwrapOptions {
        max_deviation_deg: 90.0 * 2.0 / 16.0,
        margin: 0.2 / 16.0,
        angle_limit_deg: 180.0 * 6.0 / 16.0,
        ..Default::default()
    };
    let r = unwrap(&mut m, &o).unwrap();
    assert!(
        r.warnings
            .iter()
            .any(|w| w.contains("could not be flattened")),
        "fallback not reached: {:?}",
        r.warnings
    );
    let uv = m
        .attr(AttrDomain::Corner, &o.layer)
        .and_then(|a| a.as_vec2())
        .unwrap();
    for f in m.faces() {
        for h in m.face_halfedges(f) {
            assert!(uv[h.index()]
                .iter()
                .all(|x| x.is_finite() && (-1e-4..=1.0 + 1e-4).contains(x)));
        }
    }
}

/// A pathologically unbalanced bisection (each split peels one face off a
/// 20,000-face piece): the nested solve switches to the worklist after
/// `MAX_NESTED_SPLITS` levels, so it finishes on a 1 MiB stack (wasm's main
/// stack), with the same pieces, splits and order as the worklist alone and
/// as fully nested recursion on a shallow case.
#[test]
fn unbalanced_bisection_is_depth_guarded_and_order_stable() {
    fn peel(faces: Vec<FaceId>) -> Step {
        if faces.len() == 1 {
            Step::Leaf(Pieces {
                warnings: vec![faces[0].raw().to_string()],
                ..Default::default()
            })
        } else {
            Step::Split(vec![faces[..1].to_vec(), faces[1..].to_vec()])
        }
    }
    let ids = |n: u32| (0..n).map(FaceId::new).collect::<Vec<_>>();
    let key = |t: &Pieces| (t.made.clone(), t.splits, t.warnings.clone());
    let deep = std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(move || {
            let n = 20_000u32;
            let all = ids(n);
            let ps = vec![all[..1].to_vec(), all[1..].to_vec()];
            let t = solve_pieces(ps.clone(), 0, MAX_NESTED_SPLITS, &peel);
            let flat = solve_pieces_flat(ps, &peel);
            assert_eq!(t.splits, n as usize - 1);
            let order: Vec<String> = (0..n).map(|i| i.to_string()).collect();
            assert_eq!(t.warnings, order, "leaves out of piece order");
            assert_eq!(key(&t), key(&flat), "guarded differs from the worklist");
        })
        .unwrap();
    deep.join().unwrap();
    // Shallow (no guard reached): nested == worklist == guard at every level.
    let all = ids(40);
    let ps = vec![all[..1].to_vec(), all[1..].to_vec()];
    let nested = solve_pieces(ps.clone(), 0, usize::MAX, &peel);
    for limit in [0, 1, 7] {
        assert_eq!(
            key(&solve_pieces(ps.clone(), 0, limit, &peel)),
            key(&nested)
        );
    }
    assert_eq!(key(&solve_pieces_flat(ps, &peel)), key(&nested));
}

/// A unit grid of `n` x `n` quads with hashed heights (`amp`; at 0.12 one
/// chart whose free LSCM folds, so it bisects deeply).
fn crumpled_grid(n: u32, amp: f32) -> Mesh {
    let mut pos = Vec::new();
    for j in 0..=n {
        for i in 0..=n {
            let mut h = (i as u64).wrapping_mul(0x9e3779b97f4a7c15)
                ^ (j as u64).wrapping_mul(0xc2b2ae3d27d4eb4f);
            h ^= h >> 29;
            h = h.wrapping_mul(0xbf58476d1ce4e5b9);
            h ^= h >> 32;
            let z = (h % 1024) as f32 / 1024.0 * amp;
            pos.push([i as f32 / n as f32, j as f32 / n as f32, z]);
        }
    }
    let w = n + 1;
    let faces: Vec<[u32; 4]> = (0..n)
        .flat_map(|j| (0..n).map(move |i| j * w + i))
        .map(|a| [a, a + 1, a + w + 1, a + w])
        .collect();
    Mesh::from_polygons(&pos, &faces).unwrap()
}

/// Writes planar UVs (x, 1 - y: stored v points down) into `layer` and
/// pins every boundary corner; returns those corners and their stored bits.
fn pin_boundary_planar(
    m: &mut Mesh,
    layer: &str,
) -> (Vec<crate::handles::HalfEdgeId>, Vec<[u32; 2]>) {
    // Planar UVs (x, 1 - y: stored v points down), boundary corners pinned.
    let uv: Vec<[f32; 2]> = (0..m.halfedge_slots())
        .map(|h| {
            let h = crate::handles::HalfEdgeId::new(h as u32);
            if m.is_halfedge_alive(h) && m.face(h).is_some() {
                let p = m.position(m.from_vertex(h));
                [p[0], 1.0 - p[1]]
            } else {
                [0.0, 0.0]
            }
        })
        .collect();
    m.set_attr(AttrDomain::Corner, layer, crate::attr::AttrData::Vec2(uv))
        .unwrap();
    let boundary: Vec<_> = m
        .faces()
        .flat_map(|f| m.face_halfedges(f))
        .filter(|&h| m.is_boundary_vertex(m.from_vertex(h)))
        .collect();
    set_pins(m, layer, &boundary, true);
    let held: Vec<[u32; 2]> = {
        let a = m
            .attr(AttrDomain::Corner, layer)
            .and_then(|a| a.as_vec2())
            .unwrap();
        boundary
            .iter()
            .map(|h| a[h.index()].map(f32::to_bits))
            .collect()
    };
    (boundary, held)
}

/// When the pinned solve fails, the chart keeps its free LSCM layout fitted
/// to the pins (even where that layout folds), with a warning: never
/// collapsed wedges. Flat grid (free LSCM clean) and crumpled grid (free
/// LSCM folds).
#[test]
fn failed_pinned_solve_falls_back_to_the_free_layout_with_a_warning() {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            pinned::FAIL_PINNED_FACES.store(usize::MAX, std::sync::atomic::Ordering::Relaxed);
        }
    }
    let _reset = Reset;
    // 29 x 29 = 841 faces: no other test has a pinned chart of that size.
    pinned::FAIL_PINNED_FACES.store(841, std::sync::atomic::Ordering::Relaxed);
    for amp in [0.0, 0.12] {
        let mut m = crumpled_grid(29, amp);
        let o = UnwrapOptions {
            charts: ChartMode::Seams,
            flatten: Flatten::Conformal,
            ..Default::default()
        };
        let (boundary, held) = pin_boundary_planar(&mut m, &o.layer);
        let r = unwrap(&mut m, &o).unwrap();
        assert!(
            r.warnings.iter().any(|w| w.contains("pinned solve failed")),
            "amp {amp}: {:?}",
            r.warnings
        );
        assert_eq!(r.pinned_charts, 1);
        let a = m
            .attr(AttrDomain::Corner, &o.layer)
            .and_then(|a| a.as_vec2())
            .unwrap();
        for (h, v) in boundary.iter().zip(&held) {
            assert_eq!(a[h.index()].map(f32::to_bits), *v);
        }
        let mut seen = std::collections::HashSet::new();
        for f in m.faces() {
            for h in m.face_halfedges(f) {
                let p = a[h.index()];
                assert!(p.iter().all(|x| x.is_finite()));
                seen.insert(p.map(f32::to_bits));
            }
        }
        // 30 x 30 vertices: every one keeps its own UV (no collapse).
        assert_eq!(seen.len(), 900, "amp {amp}: collapsed wedges");
    }
}

/// A chart pinned along its whole boundary skips the free flattening: one
/// chart, held by its pins, never bisected (its free LSCM folds and would
/// split it), every pinned corner kept bit for bit.
#[test]
fn pinned_chart_is_solved_whole_without_free_retries() {
    let mut m = crumpled_grid(30, 0.12);
    let o = UnwrapOptions {
        charts: ChartMode::Seams,
        flatten: Flatten::Conformal,
        ..Default::default()
    };
    let mut free = m.clone();
    let r = unwrap(&mut free, &o).unwrap();
    assert!(r.splits > 0, "the free unwrap should fold and split");
    let (boundary, held) = pin_boundary_planar(&mut m, &o.layer);
    let r = unwrap(&mut m, &o).unwrap();
    assert_eq!((r.charts, r.pinned_charts, r.splits), (1, 1, 0), "{r:?}");
    let a = m
        .attr(AttrDomain::Corner, &o.layer)
        .and_then(|a| a.as_vec2())
        .unwrap();
    for (h, v) in boundary.iter().zip(&held) {
        assert_eq!(a[h.index()].map(f32::to_bits), *v);
    }
}

/// The guard keeps real layouts: a crumpled grid chart that bisects deeply,
/// solved with every level on the worklist (limit 0) and with a few nested
/// levels, equals the fully nested solve bit for bit.
#[test]
fn worklist_and_nested_bisection_agree_on_a_real_chart() {
    let m = crumpled_grid(30, 0.12);
    let ctx = chart::Ctx::new(&m);
    let popts = ParamOpts {
        arap_iterations: 12,
        arap_above: None,
        slim_above: None,
    };
    let all: Vec<FaceId> = m.faces().collect();
    let cm = ctx.build_piece(all.clone());
    assert!(
        param::parameterize(&cm, &popts).is_err(),
        "needs a bisection"
    );
    let ps = ctx.bisect_pieces(&all).unwrap();
    let step = |f: Vec<FaceId>| piece_step(&ctx, f, &popts);
    type Key = (
        Vec<Vec<FaceId>>,
        usize,
        Vec<Vec<FaceId>>,
        Vec<Vec<[u64; 2]>>,
        Vec<String>,
    );
    let key = |t: Pieces| -> Key {
        (
            t.made,
            t.splits,
            t.deferred,
            t.done
                .iter()
                .map(|(_, uv)| uv.iter().map(|p| p.map(f64::to_bits)).collect())
                .collect(),
            t.warnings,
        )
    };
    let nested = key(solve_pieces(ps.clone(), 0, usize::MAX, &step));
    assert!(nested.1 >= 4, "only {} splits", nested.1);
    for limit in [0, 1, 2] {
        assert_eq!(
            key(solve_pieces(ps.clone(), 0, limit, &step)),
            nested,
            "limit {limit}"
        );
    }
}

/// Lightmap faces mode lays each face flat in its own plane: a twisted
/// (non-planar) face folds there, and the report counts the flipped
/// triangles `measure` finds (found by the uv_unwrap fuzz target from the
/// single-face-fallback seed).
#[test]
fn lightmap_faces_reports_folded_faces() {
    let g = |t: u8| -1.0 + 2.0 * t as f32 / 16.0;
    let pos: Vec<[f32; 3]> = [[13, 12, 14], [5, 8, 12], [5, 4, 0], [12, 14, 9], [1, 7, 10]]
        .iter()
        .map(|p| p.map(g))
        .collect();
    let mut m = Mesh::from_polygons(&pos, &[vec![0, 1, 2, 3, 4]]).unwrap();
    let r = lightmap_pack(
        &mut m,
        &LightmapOptions {
            layer: "uv2".into(),
            islands: LightmapIslands::Faces,
            ..Default::default()
        },
    )
    .unwrap();
    let q = measure(&m, "uv2").unwrap();
    assert!(q.flipped >= 1, "the twisted face should fold");
    assert_eq!(q.flipped, r.unwrap.flipped, "measured vs reported flips");
    assert!(r.unwrap.warnings.iter().any(|w| w.contains("flipped")));
}

/// Timing only (`--ignored --nocapture`, release, `rayon`): what forcing
/// faer's simplicial Cholesky costs against its AUTO choice (supernodal for
/// the largest charts) on large charts. Prints `SUPERTIME` lines: median of
/// 5 whole unwraps per mode at 4 threads, and how many factors AUTO made
/// supernodal.
#[test]
#[ignore]
#[cfg(feature = "rayon")]
fn supernodal_vs_simplicial_timing() {
    use std::sync::atomic::Ordering;
    // A 316 x 316 quad grid bent into a shallow dome: one 99,856-face chart.
    let dome = || {
        let mut m = Mesh::grid(316, 316, 2.0, 2.0);
        let vs: Vec<_> = m.vertices().collect();
        for v in vs {
            let p = m.position(v);
            m.set_position(v, [p[0], p[1], 0.3 * (p[0] * p[0] + p[1] * p[1])]);
        }
        m
    };
    let seams = UnwrapOptions {
        charts: ChartMode::Seams,
        ..Default::default()
    };
    type Case = (&'static str, Box<dyn Fn() -> Mesh>, UnwrapOptions);
    let cases: Vec<Case> = vec![
        ("dome_316x316_seams", Box::new(dome), seams),
        (
            "uv_sphere_512x256_auto",
            Box::new(|| Mesh::uv_sphere(1.0, 512, 256)),
            UnwrapOptions::default(),
        ),
        (
            "uv_sphere_256x128_auto",
            Box::new(|| Mesh::uv_sphere(1.0, 256, 128)),
            UnwrapOptions::default(),
        ),
    ];
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(4)
        .build()
        .unwrap();
    // The flag is process-wide (rayon pool threads must see it), so this
    // ignored test runs alone (`--test-threads=1`); the guard clears it even
    // if a case panics.
    struct ResetAuto;
    impl Drop for ResetAuto {
        fn drop(&mut self) {
            super::solve::AUTO_SUPERNODAL.store(false, Ordering::Relaxed);
        }
    }
    let _reset = ResetAuto;
    for (name, make, opts) in &cases {
        let mut ms = [Vec::new(), Vec::new()];
        let mut sn = [0usize; 2];
        for rep in 0..6 {
            for auto in [false, true] {
                let mut m = make();
                super::solve::AUTO_SUPERNODAL.store(auto, Ordering::Relaxed);
                super::solve::SUPERNODAL_USED.store(0, Ordering::Relaxed);
                let t = std::time::Instant::now();
                pool.install(|| unwrap(&mut m, opts).unwrap());
                let el = t.elapsed().as_secs_f64() * 1e3;
                if rep > 0 {
                    ms[auto as usize].push(el);
                }
                sn[auto as usize] = super::solve::SUPERNODAL_USED.load(Ordering::Relaxed);
            }
        }
        let med = |v: &mut Vec<f64>| {
            v.sort_by(f64::total_cmp);
            v[v.len() / 2]
        };
        let (s, a) = (med(&mut ms[0]), med(&mut ms[1]));
        println!(
            "SUPERTIME {name} simplicial_ms {s:.1} auto_ms {a:.1} ratio {:.3} auto_supernodal_factors {}",
            s / a,
            sn[1]
        );
    }
}
