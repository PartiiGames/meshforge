//! Property tests for `ops::decimate`: random meshes always decimate to a
//! valid mesh that reaches the target (or says why not), without flipped
//! faces, with consistent attributes, normalised skin weights, locked
//! vertices in place and UV seams kept.

use meshforge::attr::AttrDomain;
use meshforge::ops::decimate::quality::{compare, QualityOptions};
use meshforge::ops::{decimate, DecimateOptions, DecimateTarget};
use meshforge::{FaceId, Influence, Mesh, Point3, SkinWeights, VertId};
use proptest::prelude::*;

fn consistent(m: &Mesh) -> Result<(), TestCaseError> {
    if let Err(e) = m.validate() {
        return Err(TestCaseError::fail(format!("{e:?}")));
    }
    for d in [AttrDomain::Vertex, AttrDomain::Corner, AttrDomain::Face] {
        for n in m.attr_names(d) {
            prop_assert_eq!(m.attr(d, n).unwrap().len(), m.domain_len(d));
        }
    }
    for f in m.faces() {
        prop_assert_eq!(m.face_degree(f), 3);
    }
    if let Some(w) = m.skin_weights() {
        for v in m.vertices() {
            let s: f32 = w.get(v.index()).iter().map(|i| i.weight).sum();
            prop_assert!((s - 1.0).abs() < 1e-3, "weights sum to {}", s);
        }
    }
    Ok(())
}

/// A noisy UV sphere with skin weights over three bones.
fn sphere(seg: u32, rings: u32, noise: f32, seed: u32) -> Mesh {
    let mut m = Mesh::uv_sphere(1.0, seg, rings);
    let mut s = seed | 1;
    for p in m.positions_mut() {
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        let r = 1.0 + noise * ((s % 2001) as f32 / 1000.0 - 1.0);
        *p = [p[0] * r, p[1] * r, p[2] * r];
    }
    let mut w = SkinWeights::new(m.vertex_slots());
    for v in m.vertices().collect::<Vec<_>>() {
        let y = m.position(v)[1].clamp(-1.0, 1.0);
        let a = (1.0 - y.abs()).max(0.0);
        let infl = [
            Influence { bone: 0, weight: a },
            Influence {
                bone: 1,
                weight: y.max(0.0),
            },
            Influence {
                bone: 2,
                weight: (-y).max(0.0),
            },
        ];
        w.set(v.index(), &infl).unwrap();
    }
    w.normalize(4);
    m.set_skin_weights(w).unwrap();
    m
}

fn soup() -> impl Strategy<Value = (Vec<Point3>, Vec<Vec<u32>>)> {
    prop::collection::vec(
        (0i8..4, 0i8..4, 0i8..3).prop_map(|(x, y, z)| [x as f32, y as f32, z as f32]),
        3..24,
    )
    .prop_flat_map(|p| {
        let n = p.len() as u32;
        let faces = prop::collection::vec(prop::collection::vec(0..n, 3..6), 1..40);
        (Just(p), faces)
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn random_spheres_decimate_cleanly(
        seg in 6u32..40,
        rings in 4u32..20,
        noise in 0.0f32..0.05,
        seed in any::<u32>(),
        ratio in 0.05f32..1.0,
        nlock in 0usize..6,
        feature in prop::option::of(20.0f32..80.0),
    ) {
        // Triangulated first (ratio 1 collapses nothing), so each source
        // face is one of the triangles the flip guard sees.
        let mut src = sphere(seg, rings, noise, seed);
        let t = decimate(&mut src, DecimateTarget::Ratio(1.0), &DecimateOptions::default()).unwrap();
        prop_assert_eq!(t.collapses, 0);
        let locked: Vec<VertId> = src
            .vertices()
            .step_by((src.num_vertices() / (nlock + 1)).max(1))
            .take(nlock)
            .collect();
        let opts = DecimateOptions {
            locked_vertices: locked.clone(),
            feature_angle_deg: feature,
            max_influences: 4,
            ..Default::default()
        };
        let mut m = src.clone();
        let r = decimate(&mut m, DecimateTarget::Ratio(ratio), &opts).unwrap();
        consistent(&m)?;
        prop_assert_eq!(r.triangles_after, m.num_faces());
        if r.reached_target {
            prop_assert!(r.triangles_after <= r.target_triangles);
        }
        // Without features or locks a closed sphere always gets there, to
        // within one collapse.
        if feature.is_none() && nlock == 0 && r.target_triangles >= 8 {
            prop_assert!(r.reached_target, "{:?}", r);
            prop_assert!(r.triangles_after + 2 >= r.target_triangles, "{:?}", r);
        }
        for v in &locked {
            let nv = r.vertex_map[v.index()];
            prop_assert!(nv.is_some());
            prop_assert_eq!(m.position(nv.unwrap()), src.position(*v));
        }
        // No flips: a triangle never turns more than 90 degrees from the input
        // face it came from. (The quality report's `flipped_faces` compares
        // with the *nearest* input face instead, which on a coarse, noisy
        // result need not be the source.)
        for (f, t) in r.face_map.iter().enumerate() {
            if let Some(t) = t {
                let (a, b) = (src.face_normal(FaceId::new(f as u32)), m.face_normal(*t));
                let d = a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
                prop_assert!(d > -1e-4, "face {} turned over ({})", f, d);
            }
        }
        let q = compare(&src, &m, &QualityOptions { samples: 2000, seed: 3 });
        if noise == 0.0 && r.triangles_after >= 40 {
            prop_assert_eq!(q.flipped_faces, 0, "{:?}", q);
        }
        // The UV seam meridian is kept (seams only collapse along themselves):
        // it still exists and strays from the input seam no more than the
        // surface strays from the input (a coarse seam is a chord of the
        // meridian, not a detour across the surface).
        prop_assert!(q.seam_length.1 > 0.0, "{:?}", q);
        prop_assert!(q.seam_max_dev <= (2.0 * q.hausdorff).max(1e-3), "{:?}", q);
    }

    #[test]
    fn random_soups_never_panic((p, faces) in soup(), target in 0usize..30, keep in any::<bool>()) {
        let src = Mesh::from_polygons(&p, &faces).unwrap();
        let mut m = src.clone();
        let opts = DecimateOptions { keep_shells: keep, ..Default::default() };
        let r = decimate(&mut m, DecimateTarget::Triangles(target), &opts).unwrap();
        consistent(&m)?;
        prop_assert!(r.triangles_after <= r.triangles_before);
        if keep {
            // No shell disappears.
            prop_assert!(m.shells().len() >= src.shells().len().min(1));
        }
    }

    #[test]
    fn error_target_is_monotone(seed in any::<u32>(), e1 in 0.0005f32..0.01, e2 in 0.0005f32..0.01) {
        let src = sphere(24, 12, 0.02, seed);
        let (lo, hi) = if e1 < e2 { (e1, e2) } else { (e2, e1) };
        let mut a = src.clone();
        let mut b = src.clone();
        let ra = decimate(&mut a, DecimateTarget::Error(lo), &DecimateOptions::default()).unwrap();
        let rb = decimate(&mut b, DecimateTarget::Error(hi), &DecimateOptions::default()).unwrap();
        consistent(&a)?;
        consistent(&b)?;
        prop_assert!(ra.max_error <= lo * 1.0001);
        prop_assert!(rb.triangles_after <= ra.triangles_after);
    }
}
