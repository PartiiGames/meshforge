use super::metrics::{child_guide_deviation, density_stats, length_stats, root_offset_max};
use super::*;
use crate::math::{add, dot, length, normalize, scale, sub};
use crate::Mesh;

fn sphere(seg: u32, rings: u32) -> Mesh {
    Mesh::uv_sphere(1.0, seg, rings)
}

fn grid(n: u32) -> Mesh {
    Mesh::grid(n, n, 2.0, 2.0)
}

fn gen(mesh: &Mesh, count: u32, seed: u32) -> (Surface, Curves) {
    let s = Surface::new(mesh);
    let c = generate(
        &s,
        &GenerateOptions {
            distribute: DistributeOptions {
                count: Some(count),
                seed,
                ..Default::default()
            },
            length: 0.2,
            length_random: 0.3,
            points: 6,
            width: [0.002, 0.0005],
            length_map: Vec::new(),
            length_texture: None,
        },
    )
    .unwrap();
    (s, c)
}

#[test]
fn generate_counts_layout_and_roots_on_surface() {
    let m = sphere(32, 16);
    let (s, c) = gen(&m, 5000, 7);
    c.validate().unwrap();
    assert_eq!(c.len(), 5000);
    assert_eq!(c.num_points(), 30000);
    assert_eq!(c.uniform_points(), Some(6));
    assert_eq!(c.roots.len(), 5000);
    // Roots exactly on their triangle, and on the sphere (up to the
    // tessellation's chord error).
    assert!(root_offset_max(&c, &s.positions) < 1e-6);
    for i in 0..c.len() {
        let p = c.strand(i)[0];
        let r = length(p);
        assert!(r <= 1.0 + 1e-5 && r > 0.97, "root {i} at radius {r}");
        // Strands point outwards along the normal, length in [0.14, 0.2].
        let l = c.strand_length(i);
        assert!((0.2 * 0.7 - 1e-5..=0.2 + 1e-5).contains(&l), "length {l}");
        let d = sub(c.strand(i)[5], p);
        assert!(dot(d, p) / (length(d) * r) > 0.95);
    }
    let ls = length_stats(&c);
    assert!(ls.min >= 0.14 - 1e-5 && ls.max <= 0.2 + 1e-5 && ls.mean > 0.15);
}

#[test]
fn generate_is_deterministic_and_seeded() {
    let m = sphere(16, 8);
    let (_, a) = gen(&m, 2000, 1);
    let (_, b) = gen(&m, 2000, 1);
    let (_, c) = gen(&m, 2000, 2);
    assert_eq!(a, b);
    assert_ne!(a.positions, c.positions);
}

#[test]
fn stratified_roots_are_more_even_than_random() {
    // A flat grid: compare against uniform random points (Poisson).
    let m = grid(4);
    let (_, c) = gen(&m, 20000, 3);
    let ours: Vec<_> = (0..c.len()).map(|i| c.strand(i)[0]).collect();
    let rnd: Vec<_> = (0..20000u64)
        .map(|i| [rand01(5, i, 0) * 2.0 - 1.0, rand01(5, i, 1) * 2.0 - 1.0, 0.0])
        .collect();
    let a = density_stats(&ours, 8);
    let b = density_stats(&rnd, 8);
    assert!(a.density_cv < 0.8 * b.density_cv, "ours {a:?} random {b:?}");
    assert!(a.min_spacing > b.min_spacing);
}

#[test]
fn density_count_matches_area() {
    let m = grid(8); // 2 x 2 = area 4
    let s = Surface::new(&m);
    let o = DistributeOptions {
        density: 250.0,
        ..Default::default()
    };
    assert_eq!(s.root_count(&o).unwrap(), 1000);
    assert_eq!(s.sample_roots(&o).unwrap().len(), 1000);
}

#[test]
fn masks_restrict_roots() {
    let m = grid(8);
    let s = Surface::new(&m);
    let mut fm = vec![false; m.face_slots()];
    for f in 0..8 {
        fm[f] = true; // first row of faces
    }
    let r = s
        .sample_roots(&DistributeOptions {
            count: Some(500),
            face_mask: Some(fm.clone()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(r.len(), 500);
    assert!(r.iter().all(|x| fm[x.face as usize]));
    // Vertex weights 0 on one half: no roots there.
    let w: Vec<f32> = m.positions().iter().map(|p| if p[0] < -0.01 { 0.0 } else { 1.0 }).collect();
    let r = s
        .sample_roots(&DistributeOptions {
            count: Some(500),
            vertex_weight: Some(w),
            ..Default::default()
        })
        .unwrap();
    assert!(r.iter().all(|x| s.point(x)[0] > -0.26), "a root landed in the zero-weight half");
    // An all-zero mask is an error, not a hang.
    let e = s.sample_roots(&DistributeOptions {
        count: Some(5),
        face_mask: Some(vec![false; m.face_slots()]),
        ..Default::default()
    });
    assert_eq!(e, Err(StrandsError::EmptySurface));
}

#[test]
fn min_distance_thins() {
    let m = grid(4);
    let s = Surface::new(&m);
    let r = s
        .sample_roots(&DistributeOptions {
            count: Some(5000),
            min_distance: 0.05,
            ..Default::default()
        })
        .unwrap();
    assert!(r.len() < 5000 && r.len() > 500, "{}", r.len());
    let pts: Vec<_> = r.iter().map(|x| s.point(x)).collect();
    assert!(density_stats(&pts, 4).min_spacing >= 0.05 - 1e-6);
}

#[test]
fn children_follow_guides() {
    let m = sphere(32, 16);
    let (s, g) = gen(&m, 200, 11);
    let c = interpolate(
        &g,
        &s,
        &InterpolateOptions {
            distribute: DistributeOptions {
                count: Some(20000),
                seed: 99,
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    c.validate().unwrap();
    assert_eq!(c.len(), 20000);
    assert_eq!(c.uniform_points(), Some(6));
    assert_eq!(c.guide_index.len(), 20000);
    assert!(root_offset_max(&c, &s.positions) < 1e-6);
    // Straight radial guides, follow_normal: children stay radial and
    // their lengths stay inside the guides' range.
    let ls = length_stats(&c);
    assert!(ls.min >= 0.14 - 1e-4 && ls.max <= 0.2 + 1e-4, "{ls:?}");
    let dev = child_guide_deviation(&c, &g);
    assert!(dev.mean < 0.12, "{dev:?}");
}

#[test]
fn child_at_guide_root_copies_guide() {
    let m = grid(2);
    let s = Surface::new(&m);
    // Two hand-made guides with different shapes, rooted on the grid.
    let mut g = Curves::with_uniform(2, 3);
    g.positions = vec![
        [-0.5, -0.5, 0.0],
        [-0.5, -0.5, 0.1],
        [-0.4, -0.5, 0.2],
        [0.5, 0.5, 0.0],
        [0.5, 0.5, 0.1],
        [0.5, 0.6, 0.2],
    ];
    let c = interpolate(
        &g,
        &s,
        &InterpolateOptions {
            distribute: DistributeOptions {
                count: Some(400),
                ..Default::default()
            },
            guides: 1,
            ..Default::default()
        },
    )
    .unwrap();
    // guides = 1: every child is a translated copy of its nearest guide.
    for i in 0..c.len() {
        let ch = c.strand(i);
        let gi = c.guide_index[i] as usize;
        let gs = g.strand(gi);
        for k in 0..3 {
            let a = sub(ch[k], ch[0]);
            let b = sub(gs[k], gs[0]);
            assert!(length(sub(a, b)) < 1e-5, "child {i} point {k}");
        }
    }
}

#[test]
fn interpolate_resamples_mismatched_guides() {
    let m = grid(2);
    let s = Surface::new(&m);
    let mut g = Curves::new();
    g.positions = vec![[0.0, 0.0, 0.0], [0.0, 0.0, 0.3], [0.2, 0.2, 0.0], [0.2, 0.2, 0.1], [0.2, 0.2, 0.2], [0.2, 0.2, 0.3]];
    g.offsets = vec![0, 2, 6];
    let c = interpolate(
        &g,
        &s,
        &InterpolateOptions {
            distribute: DistributeOptions {
                count: Some(50),
                ..Default::default()
            },
            points: Some(5),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(c.uniform_points(), Some(5));
    for i in 0..c.len() {
        assert!((c.strand_length(i) - 0.3).abs() < 1e-4);
    }
}

#[test]
fn islands_keep_their_own_guides() {
    // Two separate grids far apart; guides on each point opposite ways.
    let a0 = grid(2);
    let b = {
        let mut b = grid(2);
        for p in b.positions_mut() {
            p[0] += 10.0;
        }
        b
    };
    let a = crate::ops::join_meshes(&[&a0, &b]).unwrap();
    let s = Surface::new(&a);
    let mut g = Curves::with_uniform(2, 2);
    g.positions = vec![[0.0, 0.0, 0.0], [0.0, 0.0, 0.1], [10.0, 0.0, 0.0], [10.0, 0.0, -0.1]];
    // Attach roots so the islands are known.
    let roots = s
        .sample_roots(&DistributeOptions {
            count: Some(2000),
            ..Default::default()
        })
        .unwrap();
    let pick = |x: f32| *roots.iter().find(|r| (s.point(r)[0] - x).abs() < 0.3).unwrap();
    g.roots = vec![pick(0.0), pick(10.0)];
    for i in 0..2 {
        let p = s.point(&g.roots[i]);
        let d = sub(g.strand(i)[1], g.strand(i)[0]);
        g.strand_mut(i)[0] = p;
        g.strand_mut(i)[1] = std::array::from_fn(|k| p[k] + d[k]);
    }
    let c = interpolate(
        &g,
        &s,
        &InterpolateOptions {
            distribute: DistributeOptions {
                count: Some(300),
                ..Default::default()
            },
            follow_normal: false,
            ..Default::default()
        },
    )
    .unwrap();
    for i in 0..c.len() {
        let st = c.strand(i);
        let up = st[1][2] - st[0][2];
        if st[0][0] < 5.0 {
            assert!((up - 0.1).abs() < 1e-5);
        } else {
            assert!((up + 0.1).abs() < 1e-5);
        }
    }
}

#[test]
fn errors_are_reported() {
    let m = grid(2);
    let s = Surface::new(&m);
    let o = GenerateOptions {
        points: 1,
        ..Default::default()
    };
    assert!(generate(&s, &o).is_err());
    let o = GenerateOptions {
        length: -1.0,
        ..Default::default()
    };
    assert!(generate(&s, &o).is_err());
    let o = GenerateOptions {
        distribute: DistributeOptions {
            count: Some(u32::MAX),
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(generate(&s, &o).is_err());
    assert!(interpolate(&Curves::new(), &s, &InterpolateOptions::default()).is_err());
}

#[test]
fn rotate_between_maps_a_to_b() {
    let cases = [
        ([0.0, 1.0, 0.0], [1.0, 0.0, 0.0]),
        ([0.0, 1.0, 0.0], [0.0, -1.0, 0.0]),
        ([0.6, 0.8, 0.0], [0.0, 0.0, 1.0]),
    ];
    for (a, b) in cases {
        let r = rotate_between(a, b, a);
        assert!(length(sub(r, b)) < 1e-5, "{a:?} -> {b:?} gave {r:?}");
        let x = [0.3, -0.2, 0.9];
        assert!((length(rotate_between(a, b, x)) - length(x)).abs() < 1e-5);
    }
}

#[test]
fn attributes_default_validate_and_blend_to_children() {
    let m = sphere(16, 8);
    let (s, mut g) = gen(&m, 100, 4);
    assert_eq!(g.width.len(), 100);
    assert_eq!(g.width_of(3), [0.002, 0.0005]);
    let r = g.radius_at(3);
    assert!((r[0] - 0.002).abs() < 1e-7 && (r[5] - 0.0005).abs() < 1e-7);
    assert!(r.windows(2).all(|w| w[1] <= w[0]));
    // Defaults when unset.
    assert_eq!(g.melanin_of(0), DEFAULT_MELANIN);
    assert_eq!(g.color_of(0), melanin_rgb(DEFAULT_MELANIN, DEFAULT_MELANIN_REDNESS));
    // Wrong lengths and ranges are rejected.
    g.melanin = vec![0.5; 3];
    assert!(g.validate().is_err());
    g.melanin = vec![1.5; 100];
    assert!(g.validate().is_err());
    // Guides half black, half blond: children's melanin lies between and
    // follows their guides.
    g.melanin = (0..100).map(|i| if g.strand(i)[0][1] > 0.0 { 1.0 } else { 0.0 }).collect();
    g.color = vec![[0.1, 0.2, 0.3]; 100];
    g.validate().unwrap();
    let c = interpolate(
        &g,
        &s,
        &InterpolateOptions {
            distribute: DistributeOptions {
                count: Some(2000),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    c.validate().unwrap();
    assert_eq!(c.melanin.len(), 2000);
    assert!(c.melanin_redness.is_empty());
    assert_eq!(c.color.len(), 2000);
    for i in 0..c.len() {
        let y = c.strand(i)[0][1];
        if y > 0.5 {
            assert!(c.melanin[i] > 0.99, "child {i} at y {y}: {}", c.melanin[i]);
        }
        if y < -0.5 {
            assert!(c.melanin[i] < 0.01);
        }
        assert!((c.width_of(i)[0] - 0.002).abs() < 1e-6);
    }
    // melanin_rgb: darker with melanin, redder with redness.
    let a = melanin_rgb(0.1, 0.0);
    let b = melanin_rgb(0.9, 0.0);
    assert!(b.iter().sum::<f32>() < a.iter().sum::<f32>());
    let red = melanin_rgb(0.1, 1.0);
    assert!(red[0] / red[2] > a[0] / a[2]);
}

mod groom_tests {
    use super::super::groom::*;
    use super::*;

    fn wavy(n: usize, m: u32) -> Curves {
        let mut c = Curves::with_uniform(n, m);
        for i in 0..n {
            let x = i as f32 * 0.01;
            for (k, p) in c.strand_mut(i).iter_mut().enumerate() {
                let t = k as f32 / (m - 1) as f32;
                *p = [x + 0.01 * libm::sinf(t * 12.0 + i as f32), t * 0.2, 0.01 * libm::cosf(t * 9.0)];
            }
        }
        c
    }

    fn seg_lens(c: &Curves, i: usize) -> Vec<f32> {
        c.strand(i).windows(2).map(|w| length(sub(w[1], w[0]))).collect()
    }

    #[test]
    fn trim_sets_exact_lengths_and_keeps_roots() {
        let mut c = wavy(50, 12);
        let roots: Vec<_> = (0..50).map(|i| c.strand(i)[0]).collect();
        trim(&mut c, &TrimOptions { length: Some(0.1), ..Default::default() }).unwrap();
        for i in 0..50 {
            assert!((c.strand_length(i) - 0.1).abs() < 1e-5, "{}", c.strand_length(i));
            assert_eq!(c.strand(i)[0], roots[i]);
        }
        // Growing extends the tip; factor and random shorten per strand.
        trim(&mut c, &TrimOptions { length: Some(0.3), ..Default::default() }).unwrap();
        assert!((c.strand_length(7) - 0.3).abs() < 1e-5);
        trim(&mut c, &TrimOptions { factor: 0.5, random: 0.4, seed: 3, ..Default::default() }).unwrap();
        for i in 0..50 {
            let l = c.strand_length(i);
            assert!((0.15 * 0.6 - 1e-5..=0.15 + 1e-5).contains(&l), "{l}");
        }
        // Weight 0 keeps a strand.
        let before = c.clone();
        let mut w = vec![1.0; 50];
        w[0] = 0.0;
        trim(&mut c, &TrimOptions { length: Some(0.05), weight: w, ..Default::default() }).unwrap();
        assert_eq!(c.strand(0), before.strand(0));
        assert!(trim(&mut c, &TrimOptions { length: Some(-1.0), ..Default::default() }).is_err());
    }

    #[test]
    fn smooth_reduces_curvature_and_keeps_lengths() {
        let mut c = wavy(20, 24);
        let lens: Vec<_> = (0..20).map(|i| seg_lens(&c, i)).collect();
        let bend = |c: &Curves| -> f32 {
            (0..c.len())
                .map(|i| {
                    let p = c.strand(i);
                    p.windows(3).map(|w| length(sub(add(w[0], w[2]), scale(w[1], 2.0)))).sum::<f32>()
                })
                .sum()
        };
        let b0 = bend(&c);
        let mut d = c.clone();
        smooth(&mut c, &SmoothOptions::default()).unwrap();
        let b1 = bend(&c);
        assert!(b1 < 0.75 * b0, "{b1} vs {b0}");
        smooth(&mut d, &SmoothOptions { iterations: 60, ..Default::default() }).unwrap();
        let b2 = bend(&d);
        assert!(b2 < 0.6 * b1, "{b2} vs {b1}");
        for i in 0..20 {
            for (a, b) in seg_lens(&c, i).iter().zip(&lens[i]) {
                assert!((a - b).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn straighten_full_gives_lines() {
        let mut c = wavy(10, 16);
        let l0: Vec<f32> = (0..10).map(|i| c.strand_length(i)).collect();
        straighten(&mut c, &StraightenOptions { mode: StraightenMode::Line, ..Default::default() }).unwrap();
        for i in 0..10 {
            let p = c.strand(i);
            let d = normalize(sub(p[15], p[0]));
            for q in p {
                let v = sub(*q, p[0]);
                assert!(length(sub(v, scale(d, dot(v, d)))) < 1e-4);
            }
            assert!((c.strand_length(i) - l0[i]).abs() < 1e-4);
        }
    }

    #[test]
    fn clump_pulls_tips_to_centres() {
        let mut c = Curves::with_uniform(4, 5);
        for i in 0..4 {
            for (k, p) in c.strand_mut(i).iter_mut().enumerate() {
                *p = [i as f32 * 0.1, k as f32 * 0.05, 0.0];
            }
        }
        let mut centre = Curves::with_uniform(1, 5);
        for (k, p) in centre.strand_mut(0).iter_mut().enumerate() {
            *p = [0.15, k as f32 * 0.05, 0.0];
        }
        let roots: Vec<_> = (0..4).map(|i| c.strand(i)[0]).collect();
        clump(&mut c, &centre, &[0; 4], &ClumpOptions { shape: 0.0, ..Default::default() }).unwrap();
        for i in 0..4 {
            assert_eq!(c.strand(i)[0], roots[i]);
            assert!(length(sub(c.strand(i)[4], [0.15, 0.2, 0.0])) < 1e-5);
        }
        assert!(clump(&mut c, &centre, &[1; 4], &ClumpOptions::default()).is_err());
    }

    #[test]
    fn frizz_and_curl_are_deterministic_and_rooted() {
        let base = wavy(30, 10);
        let mut a = base.clone();
        let mut b = base.clone();
        frizz(&mut a, &FrizzOptions { seed: 5, ..Default::default() }).unwrap();
        frizz(&mut b, &FrizzOptions { seed: 5, ..Default::default() }).unwrap();
        assert_eq!(a, b);
        assert_ne!(a, base);
        for i in 0..30 {
            assert_eq!(a.strand(i)[0], base.strand(i)[0]);
        }
        // Curl, every strand its own guide: a helix of the given radius
        // around each strand's line, roots kept, points doubled.
        let ids: Vec<u32> = (0..30).collect();
        let c = curl(&base, &ids, &ids, &CurlOptions { radius: 0.004, frequency: 5.0, subdivision: 1, ..Default::default() }).unwrap();
        c.validate().unwrap();
        assert_eq!(c.uniform_points(), Some(19));
        for i in 0..30 {
            assert_eq!(c.strand(i)[0], base.strand(i)[0]);
            assert!(c.strand_length(i) > base.strand_length(i));
        }
        assert!(curl(&base, &ids, &ids, &CurlOptions { radius: f32::NAN, ..Default::default() }).is_err());
        // Two strands sharing a guide end up on the same coil past the start.
        let g = guide_map(&base, 1.0, 0).unwrap();
        assert_eq!(g.0.len(), 1);
        let one = curl(&base, &g.1, &g.0, &CurlOptions { radius: 0.004, subdivision: 0, start: 0.2, ..Default::default() }).unwrap();
        // Past the start, every strand lies on the guide's coil cylinder.
        let gl = base.strand(g.0[0] as usize);
        for i in [3usize, 17] {
            for &q in &one.strand(i)[4..] {
                let d = gl
                    .windows(2)
                    .map(|w| {
                        let e = sub(w[1], w[0]);
                        let t = (dot(sub(q, w[0]), e) / dot(e, e)).clamp(0.0, 1.0);
                        length(sub(q, add(w[0], scale(e, t))))
                    })
                    .fold(f32::MAX, f32::min);
                assert!((d - 0.004).abs() < 1.5e-3, "strand {i}: {d}");
            }
        }
    }

    #[test]
    fn shape_profile_matches_blender_landmarks() {
        assert_eq!(shape_profile(0.3, 0.0), 1.0);
        assert!((shape_profile(0.3, 0.5) - 0.3).abs() < 1e-6);
        assert!((shape_profile(0.3, -0.5) - 0.7).abs() < 1e-6);
        // 0.25 -> t^0.38 (measured); 0.75 is its mirror.
        assert!((shape_profile(0.45, 0.25) - 0.738).abs() < 2e-3);
        assert!((shape_profile(0.95, 0.75) - 0.680).abs() < 2e-3);
        assert_eq!(shape_profile(0.5, 1.0), 0.0);
        assert_eq!(shape_profile(1.0, 1.0), 1.0);
    }

    #[test]
    fn straighten_root_mode_is_blenders() {
        // Shape 0 with preserved lengths: unchanged (as Blender 5.0.1).
        let base = wavy(10, 16);
        let mut c = base.clone();
        straighten(&mut c, &StraightenOptions { amount: 0.5, ..Default::default() }).unwrap();
        for i in 0..10 {
            for (a, b) in c.strand(i).iter().zip(base.strand(i)) {
                assert!(length(sub(*a, *b)) < 1e-5);
            }
        }
        // Without preserving lengths, every point moves halfway to the root.
        let mut d = base.clone();
        straighten(&mut d, &StraightenOptions { amount: 0.5, preserve_length: false, ..Default::default() }).unwrap();
        let (p, q) = (d.strand(2), base.strand(2));
        for k in 0..16 {
            let want: [f32; 3] = std::array::from_fn(|a| q[k][a] + (q[0][a] - q[k][a]) * 0.5);
            assert!(length(sub(p[k], want)) < 1e-6);
        }
    }

    #[test]
    fn comb_lays_strands_and_keeps_lengths() {
        // Straight up strands on the XZ plane (normal +Y), combed toward +X.
        let mut c = Curves::with_uniform(5, 8);
        for i in 0..5 {
            for (k, p) in c.strand_mut(i).iter_mut().enumerate() {
                *p = [i as f32, k as f32 * 0.01, 0.0];
            }
        }
        let l0 = c.strand_length(2);
        comb(
            &mut c,
            &CombOptions {
                direction: vec![[1.0, 0.0, 0.0]],
                normal: vec![[0.0, 1.0, 0.0]; 5],
                lift: 0.0,
                ..Default::default()
            },
        )
        .unwrap();
        let p = c.strand(2);
        assert!((c.strand_length(2) - l0).abs() < 1e-6);
        let d = normalize(sub(p[7], p[0]));
        assert!(d[0] > 0.9, "{d:?}");
        // A per-strand field of the wrong size is an error.
        assert!(comb(&mut c, &CombOptions { direction: vec![[1.0, 0.0, 0.0]; 3], ..Default::default() }).is_err());
    }
}

mod brush_tests {
    use super::super::brush::*;
    use super::*;

    fn furry_grid() -> (Surface, Curves) {
        let m = grid(16);
        let s = Surface::new(&m);
        let c = generate(
            &s,
            &GenerateOptions {
                distribute: DistributeOptions { count: Some(4000), seed: 2, ..Default::default() },
                length: 0.1,
                points: 6,
                ..Default::default()
            },
        )
        .unwrap();
        (s, c)
    }

    fn line() -> Stroke {
        Stroke { points: vec![[-0.5, 0.0, 0.0], [0.5, 0.0, 0.0]], radius: 0.2, falloff: Falloff::Smooth, strength: 1.0 }
    }

    #[test]
    fn comb_follows_the_stroke_inside_its_radius_only() {
        let (s, mut c) = furry_grid();
        let before = c.clone();
        let r = stroke(&mut c, Some(&s), &line(), &Brush::Comb { lift: 0.0 }).unwrap();
        assert!(r.touched > 100 && r.touched < 4000);
        for i in 0..c.len() {
            let p = c.strand(i);
            let y = p[0][1];
            if y.abs() > 0.21 || p[0][0].abs() > 0.71 {
                assert_eq!(p, before.strand(i), "strand {i} outside the brush moved");
            } else if y.abs() < 0.02 && p[0][0].abs() < 0.4 {
                let d = normalize(sub(p[5], p[0]));
                assert!(d[0] > 0.9, "strand {i} not combed along +X: {d:?}");
            }
            assert!((c.strand_length(i) - 0.1).abs() < 1e-5);
        }
    }

    #[test]
    fn grow_cut_delete_add_density() {
        let (s, mut c) = furry_grid();
        stroke(&mut c, Some(&s), &line(), &Brush::GrowShrink { factor: 2.0 }).unwrap();
        let mx = (0..c.len()).map(|i| c.strand_length(i)).fold(0.0f32, f32::max);
        assert!((mx - 0.2).abs() < 2e-3, "{mx}");
        stroke(&mut c, Some(&s), &line(), &Brush::Cut { length: 0.03 }).unwrap();
        let near: Vec<usize> = (0..c.len()).filter(|&i| c.strand(i)[0][1].abs() < 0.05 && c.strand(i)[0][0].abs() < 0.4).collect();
        assert!(near.iter().all(|&i| (c.strand_length(i) - 0.03).abs() < 1e-5));
        let n0 = c.len();
        let r = stroke(&mut c, Some(&s), &line(), &Brush::Delete).unwrap();
        assert_eq!(c.len(), n0 - r.removed);
        assert!(r.removed > 50);
        c.validate().unwrap();
        assert!((0..c.len()).all(|i| c.strand(i)[0][1].abs() > 0.05 || c.strand(i)[0][0].abs() > 0.55));
        let r = stroke(&mut c, Some(&s), &line(), &Brush::Add { count: 300, length: 0.1, points: 6, seed: 1 }).unwrap();
        assert_eq!(r.added, 300);
        c.validate().unwrap();
        assert_eq!(c.roots.len(), c.len());
        assert!(root_offset_max(&c, &s.positions) < 1e-6);
        // Density: thin a dense patch.
        let (s2, mut d) = furry_grid();
        let n1 = d.len();
        let r = stroke(&mut d, Some(&s2), &line(), &Brush::Density { density: 100.0, seed: 3 }).unwrap();
        assert!(r.removed > 0 && d.len() < n1, "{r:?}");
        d.validate().unwrap();
        // Deterministic.
        let (s3, mut e) = furry_grid();
        stroke(&mut e, Some(&s3), &line(), &Brush::Density { density: 100.0, seed: 3 }).unwrap();
        assert_eq!(d, e);
    }

    #[test]
    fn puff_smooth_pinch_keep_roots_and_lengths() {
        let (s, mut c) = furry_grid();
        stroke(&mut c, Some(&s), &line(), &Brush::Comb { lift: 0.0 }).unwrap();
        let roots: Vec<_> = (0..c.len()).map(|i| c.strand(i)[0]).collect();
        for b in [Brush::Puff, Brush::Smooth { iterations: 5 }, Brush::Pinch] {
            stroke(&mut c, Some(&s), &line(), &b).unwrap();
            for i in 0..c.len() {
                assert_eq!(c.strand(i)[0], roots[i]);
                assert!((c.strand_length(i) - 0.1).abs() < 1e-4, "{b:?}");
            }
        }
        let bad = Stroke { radius: 0.0, ..line() };
        assert!(stroke(&mut c, Some(&s), &bad, &Brush::Puff).is_err());
    }

    /// The grid's normal (the strands' direction) and a tangent.
    fn frame(c: &Curves) -> ([f32; 3], [f32; 3]) {
        let p = c.strand(0);
        let n = crate::math::normalize(crate::math::sub(p[p.len() - 1], p[0]));
        let pick = if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
        (n, crate::math::normalize(crate::math::cross(n, pick)))
    }

    fn at(a: [f32; 3], ka: f32, b: [f32; 3], kb: f32) -> [f32; 3] {
        std::array::from_fn(|i| a[i] * ka + b[i] * kb)
    }

    #[test]
    fn snake_hook_drags_tips_along_the_path() {
        let (s, mut c) = furry_grid();
        let before = c.clone();
        let (n, t) = frame(&c);
        let st = Stroke { points: vec![at(n, 0.09, t, 0.0), at(n, 0.09, t, 0.3)], radius: 0.06, falloff: Falloff::Smooth, strength: 1.0 };
        let r = stroke(&mut c, Some(&s), &st, &Brush::SnakeHook).unwrap();
        assert!(r.touched > 5, "{r:?}");
        let mut dragged = 0;
        for i in 0..c.len() {
            let (p, q) = (c.strand(i), before.strand(i));
            assert_eq!(p[0], q[0], "root {i} moved");
            assert!((c.strand_length(i) - before.strand_length(i)).abs() < 1e-4);
            if st.nearest(q[0]).0 > 0.3 {
                assert_eq!(p, q, "far strand {i} moved");
            }
            let tip_shift = crate::math::dot(crate::math::sub(p[p.len() - 1], q[q.len() - 1]), t);
            assert!(tip_shift > -1e-5, "strand {i} went backwards: {tip_shift}");
            if tip_shift > 0.03 {
                dragged += 1;
            }
        }
        assert!(dragged > 3, "no strand followed the hook");
        let dab = Stroke { points: vec![[0.0; 3]], ..st };
        assert!(stroke(&mut c, Some(&s), &dab, &Brush::SnakeHook).is_err());
        // Deterministic.
        let mut d = before.clone();
        stroke(&mut d, Some(&s), &Stroke { points: vec![at(n, 0.09, t, 0.0), at(n, 0.09, t, 0.3)], ..dab }, &Brush::SnakeHook).unwrap();
        assert_eq!(c, d);
    }

    #[test]
    fn snake_hook_long_diagonal_stroke_is_fast() {
        let m = grid(64);
        let s = Surface::new(&m);
        let mut c = generate(
            &s,
            &GenerateOptions {
                distribute: DistributeOptions { count: Some(200_000), seed: 3, ..Default::default() },
                length: 0.05,
                points: 8,
                ..Default::default()
            },
        )
        .unwrap();
        let (n, t) = frame(&c);
        let t2 = crate::math::cross(n, t);
        // Corner to corner, a small radius: thousands of steps, and the
        // path's box covers every strand.
        let a: [f32; 3] = std::array::from_fn(|k| -t[k] - t2[k] + 0.04 * n[k]);
        let b: [f32; 3] = std::array::from_fn(|k| t[k] + t2[k] + 0.04 * n[k]);
        let st = Stroke { points: vec![a, b], radius: 0.004, falloff: Falloff::Smooth, strength: 1.0 };
        let t = std::time::Instant::now();
        let r = stroke(&mut c, Some(&s), &st, &Brush::SnakeHook).unwrap();
        // The whole-path filter took about 1e10 point tests here (minutes);
        // the step grid is well under a second in release.
        assert!(t.elapsed().as_secs() < 20, "{:?}", t.elapsed());
        assert!(r.touched > 0, "{r:?}");
    }

    #[test]
    fn slide_moves_roots_along_the_surface() {
        let (s, mut c) = furry_grid();
        let before = c.clone();
        let (n, t) = frame(&c);
        let st = Stroke { points: vec![[0.0; 3], at(t, 0.3, n, 0.0)], radius: 0.1, falloff: Falloff::Constant, strength: 1.0 };
        let r = stroke(&mut c, Some(&s), &st, &Brush::Slide).unwrap();
        assert!(r.touched > 5, "{r:?}");
        c.validate().unwrap();
        let mut moved = 0;
        for i in 0..c.len() {
            let (p, q) = (c.strand(i), before.strand(i));
            // The root record and the first point agree, on the plane.
            let rp = s.point(&c.roots[i]);
            assert!(crate::math::length(crate::math::sub(rp, p[0])) < 1e-5, "strand {i}");
            assert!((c.strand_length(i) - before.strand_length(i)).abs() < 1e-4);
            if p[0] != q[0] {
                moved += 1;
                let d = crate::math::sub(p[0], q[0]);
                assert!((crate::math::dot(d, t) - 0.3).abs() < 1e-4, "strand {i} slid {d:?}");
                assert!(crate::math::dot(d, n).abs() < 1e-5);
            } else {
                assert_eq!(p, q);
            }
        }
        assert_eq!(moved, r.touched);
        // A dab has no displacement.
        assert!(stroke(&mut c, Some(&s), &Stroke { points: vec![[0.0; 3]], ..st.clone() }, &Brush::Slide).is_err());
        assert!(stroke(&mut c, None, &st, &Brush::Slide).is_err());
    }

    #[test]
    fn masks_and_painted_weights() {
        let (s, mut c) = furry_grid();
        let before = c.clone();
        let zero = vec![0.0; c.len()];
        let r = stroke_masked(&mut c, Some(&s), &line(), &Brush::Comb { lift: 0.0 }, &StrokeMask { strands: zero, ..Default::default() }).unwrap();
        assert_eq!(r.touched, 0);
        assert_eq!(c, before);
        assert!(stroke_masked(&mut c, Some(&s), &line(), &Brush::Puff, &StrokeMask { strands: vec![1.0], ..Default::default() }).is_err());
        // New strands grow only where the mask's vertex weights allow:
        // the x > 0 half of the grid.
        let vw: Vec<f32> = s.positions.iter().map(|p| if p[0] > 0.0 { 1.0 } else { 0.0 }).collect();
        let sel = StrokeMask { vertex_weight: Some(vw.clone()), ..Default::default() };
        let n0 = c.len();
        let r = stroke_masked(&mut c, Some(&s), &line(), &Brush::Add { count: 300, length: 0.1, points: 6, seed: 4 }, &sel).unwrap();
        assert!(r.added > 200, "{r:?}");
        for i in n0..c.len() {
            assert!(c.strand(i)[0][0] > -0.13, "new strand {i} outside the mask at {:?}", c.strand(i)[0]);
        }
        let n1 = c.len();
        stroke_masked(&mut c, Some(&s), &line(), &Brush::Density { density: 20000.0, seed: 5 }, &sel).unwrap();
        let mut added_left = 0;
        for i in 0..c.len() {
            let x = c.strand(i)[0][0];
            if i >= n1 && x < -0.13 {
                added_left += 1;
            }
        }
        // Density keeps strand order of survivors then appends: check the
        // tail only grew on the right.
        assert_eq!(added_left, 0);
        let none = StrokeMask { vertex_weight: Some(vec![0.0; s.positions.len()]), ..Default::default() };
        let r = stroke_masked(&mut c, Some(&s), &line(), &Brush::Add { count: 50, length: 0.1, points: 6, seed: 6 }, &none).unwrap();
        assert_eq!(r.added, 0);
        // Selection paint: a dab at the origin.
        let mut w = vec![0.0; s.positions.len()];
        let dab = Stroke { points: vec![[0.0; 3]], radius: 0.3, falloff: Falloff::Linear, strength: 1.0 };
        let k = paint_vertex_weights(&s.positions, &dab, &mut w, 1.0).unwrap();
        assert!(k > 0);
        for (v, p) in s.positions.iter().enumerate() {
            let d = crate::math::length(*p);
            let want = (1.0 - d / 0.3).max(0.0);
            assert!((w[v] - want).abs() < 1e-5, "vertex {v}: {} vs {want}", w[v]);
        }
        let half = Stroke { strength: 0.5, falloff: Falloff::Constant, ..dab.clone() };
        let w0 = w.clone();
        paint_vertex_weights(&s.positions, &half, &mut w, 0.0).unwrap();
        for v in 0..w.len() {
            assert!((w[v] - 0.5 * w0[v]).abs() < 1e-6);
        }
        assert!(paint_vertex_weights(&s.positions, &dab, &mut w, 2.0).is_err());
        assert!(paint_vertex_weights(&s.positions, &dab, &mut w[..1], 1.0).is_err());
    }
}

#[test]
fn overflowing_inputs_are_errors_not_infinities() {
    // Fuzz: guides near the float range overflowed when blended.
    let m = grid(2);
    let s = Surface::new(&m);
    assert!(generate(&s, &GenerateOptions { length: 1e30, ..Default::default() }).is_err());
    let mut g = Curves::with_uniform(2, 2);
    g.positions = vec![[0.0, 0.0, 0.0], [0.0, 0.0, 3e38], [0.5, 0.5, 0.0], [0.5, 0.5, 3e38]];
    let r = interpolate(
        &g,
        &s,
        &InterpolateOptions {
            distribute: DistributeOptions { count: Some(20), ..Default::default() },
            follow_normal: false,
            ..Default::default()
        },
    );
    if let Ok(c) = r {
        c.validate().unwrap();
    }
    let mut c = g.clone();
    let r = super::groom::trim(&mut c, &super::groom::TrimOptions { factor: 1e6, ..Default::default() });
    assert!(r.is_err());
}
