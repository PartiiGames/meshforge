use super::*;
use crate::math::add;
use crate::ops::corner_normals;

fn volume(m: &Mesh) -> f64 {
    let mut v = 0.0f64;
    for t in m.to_triangles() {
        let p = t.map(|i| m.pos[i as usize].map(|x| x as f64));
        let c = [
            p[1][1] * p[2][2] - p[1][2] * p[2][1],
            p[1][2] * p[2][0] - p[1][0] * p[2][2],
            p[1][0] * p[2][1] - p[1][1] * p[2][0],
        ];
        v += (p[0][0] * c[0] + p[0][1] * c[1] + p[0][2] * c[2]) / 6.0;
    }
    v
}

fn bits(a: &[Vec3]) -> Vec<[u32; 3]> {
    a.iter().map(|x| x.map(f32::to_bits)).collect()
}

fn near(a: Vec3, b: Vec3, tol: f32) -> bool {
    (0..3).all(|k| (a[k] - b[k]).abs() <= tol)
}

/// Distinct (vertex, normal) pairs over all face corners.
fn distinct(m: &Mesh, n: &[Vec3]) -> usize {
    let mut keys: Vec<(u32, [i64; 3])> = Vec::new();
    for f in m.faces() {
        for h in m.face_halfedges(f) {
            keys.push((
                m.from_vertex(h).raw(),
                n[h.index()].map(|x| (x * 1e4).round() as i64),
            ));
        }
    }
    keys.sort_unstable();
    keys.dedup();
    keys.len()
}

#[test]
fn no_state_is_plain_corner_normals() {
    for m in [
        Mesh::cube(1.0),
        Mesh::uv_sphere(1.0, 16, 8),
        Mesh::cylinder(1.0, 2.0, 12, true),
    ] {
        assert!(!has_shading(&m));
        assert!(hard_edges(&m).is_empty());
        for mode in [
            NormalMode::Smooth,
            NormalMode::Flat,
            NormalMode::Auto { angle_deg: 30.0 },
        ] {
            assert_eq!(
                bits(&shaded_corner_normals(&m, mode)),
                bits(&corner_normals(&m, mode))
            );
        }
    }
}

#[test]
fn flat_and_smooth_faces() {
    let mut m = Mesh::uv_sphere(1.0, 16, 8);
    assert_eq!(set_flat(&mut m, None, false), 0);
    assert!(has_shading(&m));
    let smooth = shading_normals(&m);
    assert_eq!(distinct(&m, &smooth), m.num_vertices());
    assert_eq!(set_flat(&mut m, None, true), m.num_faces());
    let flat = shading_normals(&m);
    assert_eq!(bits(&flat), bits(&corner_normals(&m, NormalMode::Flat)));
    // One flat face among smooth ones: its corners are flat, its
    // neighbours' fans stop at its edges.
    set_flat(&mut m, None, false);
    let f = FaceId::new(40);
    set_flat(&mut m, Some(&[f]), true);
    assert!(is_flat(&m, f));
    let n = shading_normals(&m);
    let fnorm = m.face_normal(f);
    for h in m.face_halfedges(f) {
        assert_eq!(n[h.index()], fnorm);
    }
    let other = m
        .faces()
        .find(|&g| {
            g != f
                && m.face_halfedges(g).all(|h| {
                    m.face_halfedges(f)
                        .all(|k| m.from_vertex(k) != m.from_vertex(h))
                })
        })
        .unwrap();
    for h in m.face_halfedges(other) {
        assert!(near(n[h.index()], smooth[h.index()], 1e-6));
    }
}

#[test]
fn sharp_edges_split_smoothing() {
    let mut m = Mesh::cube(1.0);
    set_flat(&mut m, None, false);
    assert_eq!(distinct(&m, &shading_normals(&m)), 8);
    for e in edges_sharper_than(&m, 30.0) {
        m.set_sharp(e, true);
    }
    assert_eq!(m.num_sharp(), 12);
    let n = shading_normals(&m);
    assert_eq!(distinct(&m, &n), 24);
    for f in m.faces() {
        for h in m.face_halfedges(f) {
            assert!(near(n[h.index()], m.face_normal(f), 1e-6));
        }
    }
    // Sharp edges also bind the plain modes (export auto/smooth).
    assert_eq!(
        distinct(&m, &shaded_corner_normals(&m, NormalMode::Smooth)),
        24
    );
    // A sphere: one marked ring splits the shading into two caps.
    let mut s = Mesh::uv_sphere(1.0, 16, 8);
    let eq: Vec<EdgeId> = s
        .edges()
        .filter(|&e| {
            let (a, b) = s.edge_vertices(e);
            s.position(a)[2].abs() < 1e-5 && s.position(b)[2].abs() < 1e-5
        })
        .collect();
    assert_eq!(eq.len(), 16);
    for &e in &eq {
        s.set_sharp(e, true);
    }
    assert_eq!(distinct(&s, &shading_normals(&s)), s.num_vertices() + 16);
}

#[test]
fn auto_smooth_angle_matches_auto_mode() {
    let mut m = Mesh::cylinder(1.0, 2.0, 24, true);
    set_flat(&mut m, None, false);
    for e in edges_sharper_than(&m, 30.0) {
        m.set_sharp(e, true);
    }
    let a = shading_normals(&m);
    let b = corner_normals(&m, NormalMode::Auto { angle_deg: 30.0 });
    for f in m.faces() {
        for h in m.face_halfedges(f) {
            assert!(near(a[h.index()], b[h.index()], 1e-6));
        }
    }
}

fn corner_fan(a: f32, b: f32, c: f32) -> Mesh {
    let pos = [[0.0, 0.0, 0.0], [a, 0.0, 0.0], [0.0, b, 0.0], [0.0, 0.0, c]];
    Mesh::from_polygons(&pos, &[[0u32, 1, 2], [0, 2, 3], [0, 3, 1]]).unwrap()
}

fn at_v0(m: &Mesh, n: &[Vec3]) -> Vec3 {
    let h = m
        .faces()
        .flat_map(|f| m.face_halfedges(f))
        .find(|&h| m.from_vertex(h).raw() == 0)
        .unwrap();
    n[h.index()]
}

/// Corner normals measured on Blender 5.0.1 (Weighted Normal modifier
/// applied, face-area mode, threshold 0.01) on the same three-face fan.
#[test]
fn weighted_area_matches_blender_probe() {
    let m = corner_fan(1.0, 2.0, 3.0);
    // 51 and 52 follow 50 / weight; from 53 on 2 / (weight - 50) is the
    // smaller factor (the min switch in the module docs).
    let cases: [(u32, Vec3); 10] = [
        (10, [0.114175, 0.285413, 0.951580]),
        (25, [0.514498, 0.514522, 0.685973]),
        (50, [0.857149, 0.428536, 0.285748]),
        (51, [0.862924, 0.422979, 0.276498]),
        (52, [0.868380, 0.417473, 0.267643]),
        (53, [0.939467, 0.313115, 0.139144]),
        (55, [0.979251, 0.195816, 0.052181]),
        (75, [0.999199, 0.039970, 0.002109]),
        (99, [0.999791, 0.020420, 0.000575]),
        (100, [1.0, 0.0, 0.0]),
    ];
    for (w, want) in cases {
        let o = WeightedNormalOptions {
            weight: w,
            ..Default::default()
        };
        let got = at_v0(&m, &weighted_normals(&m, &o));
        assert!(near(got, want, 2e-4), "weight {w}: {got:?} vs {want:?}");
    }
    let o = WeightedNormalOptions {
        weight: 1,
        ..Default::default()
    };
    assert!(near(
        at_v0(&m, &weighted_normals(&m, &o)),
        [0.0, 0.0, 1.0],
        1e-6
    ));
    // Ties share a rank: areas 1, 1, 0.5 at weight 25 weigh 1, 1, 1.
    let t = corner_fan(1.0, 1.0, 2.0);
    let o = WeightedNormalOptions {
        weight: 25,
        ..Default::default()
    };
    let s = 1.0 / 3f32.sqrt();
    assert!(near(at_v0(&t, &weighted_normals(&t, &o)), [s, s, s], 1e-5));
}

/// Threshold: values within it of their rank's first value share the rank
/// (Blender probe: 1.012, 1.006 one rank, 1.0 the next at threshold 0.01).
#[test]
fn weighted_threshold_anchors_on_rank_start() {
    let abc = (2.0f64 * 1.012 * 2.0 * 1.006 * 2.0).sqrt();
    let m = corner_fan(
        (abc / (2.0 * 1.012)) as f32,
        (abc / (2.0 * 1.006)) as f32,
        (abc / 2.0) as f32,
    );
    let o = WeightedNormalOptions {
        weight: 25,
        ..Default::default()
    };
    let n = at_v0(&m, &weighted_normals(&m, &o));
    // Blender's weights (relative): face areas [1.0, 1.012, 1.006] -> [1, .50603, .50305].
    let w = [1.0f32, 0.50603, 0.50305];
    let fnm = m.face_normals();
    let mut want = [0.0; 3];
    for (k, f) in m.faces().enumerate() {
        want = add(want, scale(fnm[f.index()], w[k]));
    }
    assert!(near(n, normalize(want), 2e-4), "{n:?}");
}

/// Angle and area-angle modes on a skewed fan (Blender probe weights).
#[test]
fn weighted_angle_modes_match_blender_probe() {
    let pos = [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.3, 1.0, 0.0],
        [0.2, 0.1, 1.0],
    ];
    let m = Mesh::from_polygons(&pos, &[[0u32, 1, 2], [0, 2, 3], [0, 3, 1]]).unwrap();
    let fnm = m.face_normals();
    let cases = [
        (WeightMode::CornerAngle, 50, [0.90056f32, 1.0, 0.96745]),
        (WeightMode::CornerAngle, 25, [1.0, 0.27764, 0.53714]),
        (WeightMode::CornerAngle, 75, [0.00575, 1.0, 0.07738]),
        (WeightMode::FaceAreaAngle, 50, [0.85141, 1.0, 0.91914]),
        (WeightMode::FaceAreaAngle, 25, [1.0, 0.29366, 0.53981]),
        (WeightMode::FaceAreaAngle, 75, [0.00552, 1.0, 0.07358]),
        (WeightMode::FaceArea, 25, [0.99503, 0.5263, 1.0]),
        (WeightMode::FaceArea, 75, [0.0757, 1.0, 0.07601]),
    ];
    for (mode, w, ws) in cases {
        let o = WeightedNormalOptions {
            mode,
            weight: w,
            ..Default::default()
        };
        let got = at_v0(&m, &weighted_normals(&m, &o));
        let mut want = [0.0; 3];
        for (k, f) in m.faces().enumerate() {
            want = add(want, scale(fnm[f.index()], ws[k]));
        }
        assert!(
            near(got, normalize(want), 3e-4),
            "{mode:?} {w}: {got:?} vs {:?}",
            normalize(want)
        );
    }
}

#[test]
fn weighted_keep_sharp_and_degenerate() {
    let mut m = Mesh::cube(1.0);
    for e in edges_sharper_than(&m, 30.0) {
        m.set_sharp(e, true);
    }
    let o = WeightedNormalOptions {
        keep_sharp: true,
        ..Default::default()
    };
    let n = weighted_normals(&m, &o);
    for f in m.faces() {
        for h in m.face_halfedges(f) {
            assert!(near(n[h.index()], m.face_normal(f), 1e-6));
        }
    }
    // Without keep_sharp the cube's corners are the diagonal.
    let n = weighted_normals(&m, &WeightedNormalOptions::default());
    let s = 1.0 / 3f32.sqrt();
    for f in m.faces() {
        for h in m.face_halfedges(f) {
            assert!(n[h.index()].iter().all(|x| (x.abs() - s).abs() < 1e-5));
        }
    }
    // Empty mesh, n-gon, degenerate (zero-area) face: no panic, unit or face normals.
    assert!(weighted_normals(&Mesh::new(), &WeightedNormalOptions::default()).is_empty());
    let ring: Vec<[f32; 3]> = (0..7)
        .map(|i| {
            let a = i as f32 * 0.9;
            [a.cos(), a.sin(), 0.0]
        })
        .collect();
    let g = Mesh::from_polygons(&ring, &[(0..7u32).collect::<Vec<_>>()]).unwrap();
    let n = weighted_normals(&g, &WeightedNormalOptions::default());
    for h in g.face_halfedges(FaceId::new(0)) {
        assert!(near(n[h.index()], [0.0, 0.0, 1.0], 1e-6));
    }
    let d = Mesh::from_polygons(
        &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]],
        &[[0u32, 1, 2]],
    )
    .unwrap();
    let n = weighted_normals(&d, &WeightedNormalOptions::default());
    assert!(n.iter().all(|x| x.iter().all(|c| c.is_finite())));
}

#[test]
fn weighted_is_thread_independent() {
    let mut m = Mesh::uv_sphere(1.0, 64, 32);
    for (i, p) in m.positions_mut().iter_mut().enumerate() {
        p[0] *= 1.0 + 0.1 * ((i * 7 % 13) as f32 / 13.0);
    }
    for mode in [
        WeightMode::FaceArea,
        WeightMode::CornerAngle,
        WeightMode::FaceAreaAngle,
    ] {
        let o = WeightedNormalOptions {
            mode,
            weight: 70,
            ..Default::default()
        };
        let a = weighted_normals(&m, &o);
        #[cfg(feature = "rayon")]
        {
            for t in [1, 3] {
                let b = rayon::ThreadPoolBuilder::new()
                    .num_threads(t)
                    .build()
                    .unwrap()
                    .install(|| weighted_normals(&m, &o));
                assert_eq!(bits(&a), bits(&b));
            }
        }
        assert_eq!(bits(&a), bits(&weighted_normals(&m, &o)));
    }
}

/// A cube built with three faces wound the wrong way.
fn messy_cube() -> Mesh {
    let c = Mesh::cube(1.0);
    let pos: Vec<[f32; 3]> = c.vertices().map(|v| c.position(v)).collect();
    let mut faces: Vec<Vec<u32>> = c
        .faces()
        .map(|f| {
            c.face_halfedges(f)
                .map(|h| c.from_vertex(h).raw())
                .collect()
        })
        .collect();
    for k in [0, 2, 5] {
        faces[k].reverse();
    }
    Mesh::from_polygons(&pos, &faces).unwrap()
}

#[test]
fn recalculate_closed_mesh() {
    let mut m = messy_cube();
    assert!(winding_conflicts(&m) > 0);
    assert!(
        m.num_vertices() > 8,
        "the builder split the inconsistent edges"
    );
    let r = recalculate_normals(&mut m, false, None);
    assert_eq!(r.regions, 1);
    assert_eq!(r.flipped, 3, "{r:?}");
    assert_eq!(winding_conflicts(&m), 0);
    assert_eq!((m.num_vertices(), m.num_faces(), m.num_edges()), (8, 6, 12));
    assert!(volume(&m) > 0.0);
    assert!(m.validate().is_ok());
    // Already consistent: nothing changes, ids stay.
    let before = m.clone();
    let r = recalculate_normals(&mut m, false, None);
    assert_eq!((r.flipped, r.remap.is_none()), (0, true));
    assert_eq!(m, before);
    // Inside.
    let r = recalculate_normals(&mut m, true, None);
    assert_eq!(r.flipped, 6);
    assert!(volume(&m) < 0.0);
    assert_eq!(m.num_vertices(), 8);
}

#[test]
fn recalculate_open_and_selection() {
    // A flat open grid with every fifth face flipped (face 0 among them):
    // one region, face 0's winding kept (as Blender does).
    let g = Mesh::grid(6, 6, 1.0, 1.0);
    let pos: Vec<[f32; 3]> = g.vertices().map(|v| g.position(v)).collect();
    let mut faces: Vec<Vec<u32>> = g
        .faces()
        .map(|f| {
            g.face_halfedges(f)
                .map(|h| g.from_vertex(h).raw())
                .collect()
        })
        .collect();
    for k in (0..faces.len()).step_by(5) {
        faces[k].reverse();
    }
    let mut m = Mesh::from_polygons(&pos, &faces).unwrap();
    assert!(winding_conflicts(&m) > 0);
    let r = recalculate_normals(&mut m, false, None);
    assert_eq!(winding_conflicts(&m), 0);
    assert_eq!(r.flipped, faces.len() - faces.len().div_ceil(5));
    assert_eq!(m.num_vertices(), g.num_vertices());
    let down = m.faces().filter(|&f| m.face_normal(f)[2] < 0.0).count();
    assert_eq!(down, m.num_faces());
    // Selection: flip two faces of a cube, recalc only them.
    let mut c = Mesh::cube(1.0);
    let sel = [FaceId::new(1), FaceId::new(4)];
    let r = flip_faces(&mut c, Some(&sel));
    assert_eq!(r.flipped, 2);
    assert!(winding_conflicts(&c) > 0);
    let back: Vec<FaceId> = sel
        .iter()
        .map(|&f| r.remap.as_ref().unwrap().face(f).unwrap())
        .collect();
    let r = recalculate_normals(&mut c, false, Some(&back));
    assert_eq!(r.flipped, 2);
    assert_eq!(winding_conflicts(&c), 0);
    assert_eq!(c.num_vertices(), 8);
    assert!(volume(&c) > 0.0);
}

#[test]
fn flip_keeps_flags_and_layers() {
    let mut m = Mesh::cube(1.0);
    let e = m.edges().next().unwrap();
    let (a, b) = m.edge_vertices(e);
    m.set_seam(e, true);
    m.set_sharp(e, true);
    set_flat(&mut m, Some(&[FaceId::new(2)]), true);
    set_custom_normals(&mut m, None, |_| [0.0, 0.0, 1.0]);
    let v0 = volume(&m);
    let r = flip_faces(&mut m, None);
    assert_eq!(r.flipped, 6);
    assert!((volume(&m) + v0).abs() < 1e-6);
    // Every face turned: in place, nothing renumbered.
    assert!(r.remap.is_none());
    m.validate().unwrap();
    let h = m.find_halfedge(a, b).unwrap();
    assert!(m.is_seam(h.edge()) && m.is_sharp(h.edge()));
    assert!(is_flat(&m, FaceId::new(2)));
    // Part of it: rebuilt and renumbered.
    let mut p = Mesh::cube(1.0);
    p.set_sharp(e, true);
    let r = flip_faces(&mut p, Some(&[FaceId::new(0)]));
    let rm = r.remap.unwrap();
    let (pa, pb) = (rm.vertex(a).unwrap(), rm.vertex(b).unwrap());
    assert!(p.is_sharp(p.find_halfedge(pa, pb).unwrap().edge()));
    let n = m
        .attr(AttrDomain::Corner, NORMAL)
        .unwrap()
        .as_vec3()
        .unwrap();
    for f in m.faces() {
        for h in m.face_halfedges(f) {
            assert_eq!(n[h.index()], [0.0, 0.0, -1.0]);
        }
    }
    flip_faces(&mut m, None);
    assert!((volume(&m) - v0).abs() < 1e-6);
    assert_eq!(m.num_vertices(), 8);
    // Nothing to flip.
    assert!(flip_faces(&mut m, Some(&[])).remap.is_none());
    assert!(flip_faces(&mut Mesh::new(), None).remap.is_none());
}

#[test]
fn custom_normals_from_direction_and_surface() {
    let mut m = Mesh::cube(1.0);
    let top: Vec<FaceId> = m.faces().filter(|&f| m.face_normal(f)[2] > 0.5).collect();
    assert_eq!(
        set_custom_normals(&mut m, Some(&top), |_| [0.0, 1.0, 1.0]),
        4
    );
    let n = m
        .attr(AttrDomain::Corner, NORMAL)
        .unwrap()
        .as_vec3()
        .unwrap()
        .to_vec();
    let s = 1.0 / 2f32.sqrt();
    for f in m.faces() {
        for h in m.face_halfedges(f) {
            if top.contains(&f) {
                assert!(near(n[h.index()], [0.0, s, s], 1e-6));
            } else {
                // The rest keep the cube's auto-smooth (flat) normals.
                assert!(near(n[h.index()], m.face_normal(f), 1e-6));
            }
        }
    }
    assert!(has_shading(&m));
    assert_eq!(bits(&effective_normals(&m)), bits(&n));
}

#[cfg(feature = "command")]
#[test]
fn transfer_from_sphere_is_radial() {
    let mut src = Mesh::uv_sphere(1.0, 48, 24);
    set_flat(&mut src, None, false);
    let mut t = Mesh::uv_sphere(0.9, 13, 7);
    let n = nearest_surface_normals(&t, &src);
    assert_eq!(n.len(), t.halfedge_slots());
    for f in t.faces() {
        for h in t.face_halfedges(f) {
            let r = normalize(t.position(t.from_vertex(h)));
            assert!(dot(n[h.index()], r) > 0.999, "{h:?}");
        }
    }
    let k = set_custom_normals(&mut t, None, |h| n[h.index()]);
    assert_eq!(k, t.num_halfedges());
    // An empty source gives zeros (the corners then keep their normals).
    assert!(nearest_surface_normals(&t, &Mesh::new())
        .iter()
        .all(|x| *x == [0.0; 3]));
}

/// Per corner: a cube's corners copy the source cube's hard edges (each
/// corner finds the source face on its own side), not one blend per vertex.
#[cfg(feature = "command")]
#[test]
fn transfer_is_per_corner_and_keeps_hard_edges() {
    let src = Mesh::cube(1.0);
    let t = Mesh::cube(0.98);
    let n = nearest_surface_normals(&t, &src);
    for f in t.faces() {
        let fnrm = t.face_normal(f);
        for h in t.face_halfedges(f) {
            assert!(dot(n[h.index()], fnrm) > 0.9999, "{h:?}: {:?} vs {fnrm:?}", n[h.index()]);
        }
    }
}

#[test]
fn whole_flip_in_place_moves_corner_layers() {
    // Closed and open, with a corner layer whose value names its corner
    // (face, vertex), so it must follow the corner to its new half-edge.
    for mut m in [Mesh::cube(1.0), Mesh::grid(3, 2, 1.0, 1.0)] {
        let tag = |m: &Mesh, h: HalfEdgeId| {
            let x = &m.he[h.index()];
            [x.face as f32, x.from as f32]
        };
        let mut uv = vec![[0.0f32; 2]; m.he.len()];
        for f in m.faces() {
            for h in m.face_halfedges(f) {
                uv[h.index()] = tag(&m, h);
            }
        }
        m.set_attr(AttrDomain::Corner, crate::attr::UV0, AttrData::Vec2(uv))
            .unwrap();
        let before = m.clone();
        let fnorm: Vec<Vec3> = m.faces().map(|f| m.face_normal(f)).collect();
        let r = flip_faces(&mut m, None);
        assert_eq!(r.flipped, m.num_faces());
        m.validate().unwrap();
        let uv = m
            .attr(AttrDomain::Corner, crate::attr::UV0)
            .unwrap()
            .as_vec2()
            .unwrap();
        for (k, f) in m.faces().enumerate() {
            let n = m.face_normal(f);
            assert!(near(n, scale(fnorm[k], -1.0), 1e-6));
            for h in m.face_halfedges(f) {
                assert_eq!(uv[h.index()], tag(&m, h));
            }
        }
        // Boundary vertices keep a boundary outgoing half-edge.
        for v in m.vertices() {
            if m.is_boundary_vertex(v) {
                assert_eq!(m.he[m.v_he[v.index()] as usize].face, NONE);
            }
        }
        flip_faces(&mut m, None);
        assert_eq!(m.he, before.he);
        assert_eq!(m.cattrs, before.cattrs);
    }
}

/// Two quads that meet along a border at the same positions: wound
/// consistently they are separate shells and stay so (no weld); wound in
/// conflict (a half-edge mesh cannot join them) they are welded once the
/// second one turns.
#[test]
fn recalculate_welds_only_conflicting_borders() {
    let pos = [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
        [1.0, 0.0, 0.0],
        [2.0, 0.0, 0.0],
        [2.0, 1.0, 0.0],
        [1.0, 1.0, 0.0],
    ];
    let touching = Mesh::from_polygons(&pos, &[[0u32, 1, 2, 3], [4, 5, 6, 7]]).unwrap();
    assert_eq!(touching.num_vertices(), 8);
    assert_eq!(winding_conflicts(&touching), 0);
    let mut m = touching.clone();
    let r = recalculate_normals(&mut m, false, None);
    assert_eq!((r.flipped, r.regions), (0, 2), "{r:?}");
    assert_eq!(m.num_vertices(), 8, "separate shells stay separate");
    let mut m = touching.clone();
    flip_faces(&mut m, None);
    assert_eq!(m.num_vertices(), 8);
    let mut m = touching;
    let r = flip_faces(&mut m, Some(&[FaceId::new(1)]));
    assert_eq!(m.num_vertices(), 8, "a partial flip welds nothing: {r:?}");
    // In conflict: the second quad wound the other way.
    let conflict = Mesh::from_polygons(&pos, &[[0u32, 1, 2, 3], [7, 6, 5, 4]]).unwrap();
    assert_eq!(winding_conflicts(&conflict), 1);
    let mut m = conflict;
    let r = recalculate_normals(&mut m, false, None);
    assert_eq!((r.flipped, r.regions, r.dropped), (1, 1, 0), "{r:?}");
    assert_eq!(m.num_vertices(), 6, "welded along the shared border");
    assert_eq!(winding_conflicts(&m), 0);
    m.validate().unwrap();
}

/// Two cubes with one edge in common, welded there: the builder cuts them
/// apart again, and all four edges it makes of that one keep their marks.
#[test]
fn a_rebuild_keeps_marks_on_copied_edges() {
    let cube = &Mesh::cube(1.0);
    let mut pos = cube.positions().to_vec();
    pos.extend(cube.positions().iter().map(|p| add(*p, [1.0, 1.0, 0.0])));
    let faces: Vec<Vec<u32>> = [0, 8]
        .iter()
        .flat_map(|k| {
            cube.faces()
                .map(move |f| cube.face_vertices(f).map(|v| v.raw() + k).collect())
                .collect::<Vec<_>>()
        })
        .collect();
    let mut m = Mesh::from_polygons(&pos, &faces).unwrap();
    for e in m.edges().collect::<Vec<_>>() {
        m.set_seam(e, true);
        m.set_sharp(e, true);
    }
    let rep: Vec<u32> = pos
        .iter()
        .map(|p| pos.iter().position(|q| q == p).unwrap() as u32)
        .collect();
    assert_eq!((8..16).filter(|&v| rep[v] < 8).count(), 2);
    let flip = vec![true; m.face_slots()];
    rebuild_flipped(&mut m, &flip, &rep, false);
    assert_eq!((m.num_vertices(), m.num_edges()), (16, 26));
    assert_eq!((m.seam_edges().len(), m.sharp_edges().len()), (26, 26));
}
