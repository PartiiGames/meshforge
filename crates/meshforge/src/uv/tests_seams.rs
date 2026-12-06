//! Marked seams, pins and relax.

use super::tests::mechanical;
use super::*;
use crate::handles::HalfEdgeId;

fn seams_opts() -> UnwrapOptions {
    UnwrapOptions {
        charts: ChartMode::Seams,
        ..Default::default()
    }
}

/// A cylinder side (open tube) with one marked vertical seam.
fn tube() -> (Mesh, Vec<EdgeId>) {
    let mut m = Mesh::cylinder(1.0, 2.0, 24, false);
    m.remove_attr(AttrDomain::Corner, "uv0");
    let e = m
        .edges()
        .find(|&e| {
            let (a, b) = m.edge_vertices(e);
            let (p, q) = (m.position(a), m.position(b));
            (p[0] - q[0]).abs() < 1e-6 && (p[2] - q[2]).abs() < 1e-6 && p[0] > 0.99
        })
        .expect("vertical edge at +x");
    m.set_seam(e, true);
    (m, vec![e])
}

fn uv_at(m: &Mesh, layer: &str, h: HalfEdgeId) -> [f32; 2] {
    m.attr(AttrDomain::Corner, layer)
        .unwrap()
        .as_vec2()
        .unwrap()[h.index()]
}

#[test]
fn marked_seams_cut_in_every_mode() {
    for charts in [ChartMode::Seams, ChartMode::Auto, ChartMode::Project] {
        let (mut m, seams) = tube();
        let r = unwrap(
            &mut m,
            &UnwrapOptions {
                charts,
                ..Default::default()
            },
        )
        .unwrap();
        let found = seams_from_layer(&m, "uv0");
        for e in &seams {
            assert!(found.contains(e), "{charts:?}: marked seam not cut");
        }
        assert!(r.seam_edges >= 1);
        let met = measure(&m, "uv0").unwrap();
        assert_eq!(met.flipped, 0, "{charts:?}");
    }
    // Seam mode on the tube: exactly the marked seam, one chart, no stretch.
    let (mut m, _) = tube();
    let r = unwrap(&mut m, &seams_opts()).unwrap();
    assert_eq!(r.charts, 1);
    assert_eq!(r.seam_edges, 1);
    assert_eq!(r.topology_cuts, 0);
    assert!(measure(&m, "uv0").unwrap().max_stretch < 1.01);
    // Ignored when asked.
    let (mut m, _) = tube();
    let r = unwrap(
        &mut m,
        &UnwrapOptions {
            use_marked_seams: false,
            ..seams_opts()
        },
    )
    .unwrap();
    // The tube still needs a cut to become a disk: a topology cut.
    assert_eq!(r.topology_cuts, 1);
}

#[test]
fn seams_follow_compact_and_unwrap_is_deterministic() {
    let mut m = mechanical();
    let marked: Vec<EdgeId> = m.edges().filter(|e| e.raw() % 7 == 0).collect();
    for &e in &marked {
        m.set_seam(e, true);
    }
    let mut a = m.clone();
    let mut b = m.clone();
    unwrap(&mut a, &seams_opts()).unwrap();
    unwrap(&mut b, &seams_opts()).unwrap();
    assert_eq!(a, b);
    let found = seams_from_layer(&a, "uv0");
    for e in marked {
        if !a.is_boundary_edge(e) {
            assert!(found.contains(&e));
        }
    }
}

#[cfg(feature = "gltf")]
#[test]
fn seams_round_trip_through_glb() {
    use crate::io::gltf::{export_glb, import_with, ImportOptions};
    let (mut m, _) = tube();
    for e in m.edges().filter(|e| e.raw() % 5 == 0).collect::<Vec<_>>() {
        m.set_seam(e, true);
    }
    unwrap(&mut m, &seams_opts()).unwrap();
    let want: std::collections::BTreeSet<[[u32; 3]; 2]> = m
        .seam_edges()
        .into_iter()
        .map(|e| {
            let (a, b) = m.edge_vertices(e);
            let k = |v: VertIdLike| m.position(v).map(f32::to_bits);
            let (p, q) = (k(a), k(b));
            [p.min(q), p.max(q)]
        })
        .collect();
    let glb = export_glb(&crate::Scene::from_mesh("m", m.clone())).unwrap();
    let (s, _) = import_with(&glb, &ImportOptions::default(), None).unwrap();
    let back = &s.objects[0].mesh;
    let got: std::collections::BTreeSet<[[u32; 3]; 2]> = back
        .seam_edges()
        .into_iter()
        .map(|e| {
            let (a, b) = back.edge_vertices(e);
            let k = |v: VertIdLike| back.position(v).map(f32::to_bits);
            let (p, q) = (k(a), k(b));
            [p.min(q), p.max(q)]
        })
        .collect();
    assert_eq!(want.len(), m.num_seams());
    assert_eq!(want, got);
    // Without seams no extras are written.
    let plain = export_glb(&crate::Scene::from_mesh("c", Mesh::cube(1.0))).unwrap();
    assert!(!String::from_utf8_lossy(&plain).contains(crate::io::gltf::SEAMS_EXTRA));
}

#[cfg(feature = "gltf")]
type VertIdLike = crate::handles::VertId;

/// Corners of the face-boundary vertices at the tube's bottom ring.
fn bottom_corners(m: &Mesh) -> Vec<HalfEdgeId> {
    m.faces()
        .flat_map(|f| m.face_halfedges(f))
        .filter(|&h| m.position(m.from_vertex(h))[1] < -0.99)
        .collect()
}

#[test]
fn pinned_charts_keep_pins_exactly() {
    let (mut m, _) = tube();
    unwrap(&mut m, &seams_opts()).unwrap();
    // Pin the bottom ring, then move its UVs (squeeze them to the left
    // half): re-unwrapping must keep the moved values exactly.
    let pins = bottom_corners(&m);
    assert_eq!(set_pins(&mut m, "uv0", &pins, true), pins.len());
    assert_eq!(num_pinned(&m, "uv0"), pins.len());
    {
        let uv = m
            .attr_mut(AttrDomain::Corner, "uv0")
            .unwrap()
            .as_vec2_mut()
            .unwrap();
        for h in &pins {
            uv[h.index()][0] *= 0.5;
        }
    }
    let before: Vec<[f32; 2]> = pins.iter().map(|&h| uv_at(&m, "uv0", h)).collect();
    for flatten in [Flatten::Isometric, Flatten::Conformal] {
        let mut mm = m.clone();
        let r = unwrap(
            &mut mm,
            &UnwrapOptions {
                flatten,
                ..seams_opts()
            },
        )
        .unwrap();
        assert_eq!(r.pinned_charts, 1);
        for (h, b) in pins.iter().zip(&before) {
            assert_eq!(uv_at(&mm, "uv0", *h), *b);
        }
        let met = measure(&mm, "uv0").unwrap();
        assert_eq!(met.flipped, 0, "{flatten:?}");
    }
    // Pins off: the chart is packed again and moves.
    let mut mm = m.clone();
    let r = unwrap(
        &mut mm,
        &UnwrapOptions {
            use_pins: false,
            ..seams_opts()
        },
    )
    .unwrap();
    assert_eq!(r.pinned_charts, 0);
    assert!(pins
        .iter()
        .zip(&before)
        .any(|(h, b)| uv_at(&mm, "uv0", *h) != *b));
    // Unpin everything: the layer goes away.
    assert_eq!(set_pins(&mut m, "uv0", &pins, false), pins.len());
    assert!(m.attr(AttrDomain::Corner, "uv0_pin").is_none());
}

#[test]
fn one_pin_moves_the_chart_onto_it() {
    let mut m = Mesh::cube(1.0);
    m.remove_attr(AttrDomain::Corner, "uv0");
    let all: Vec<EdgeId> = m.edges().collect();
    for e in all {
        m.set_seam(e, true);
    }
    unwrap(&mut m, &seams_opts()).unwrap();
    let f = m.faces().next().unwrap();
    let h = m.face_halfedges(f).next().unwrap();
    set_pins(&mut m, "uv0", &[h], true);
    m.attr_mut(AttrDomain::Corner, "uv0")
        .unwrap()
        .as_vec2_mut()
        .unwrap()[h.index()] = [0.9, 0.1];
    let r = unwrap(&mut m, &seams_opts()).unwrap();
    assert_eq!(r.pinned_charts, 1);
    assert_eq!(r.charts, 6);
    assert_eq!(uv_at(&m, "uv0", h), [0.9, 0.1]);
    assert_eq!(measure(&m, "uv0").unwrap().flipped, 0);
}

#[test]
fn relax_reduces_stretch_and_keeps_pins() {
    // Planar projection of a sphere stretches the steep faces; relax must
    // lower stretch without flips and keep pinned corners exactly.
    let mut m = Mesh::uv_sphere(1.0, 32, 16);
    m.remove_attr(AttrDomain::Corner, "uv0");
    unwrap(
        &mut m,
        &UnwrapOptions {
            charts: ChartMode::Project,
            angle_limit_deg: 120.0,
            ..Default::default()
        },
    )
    .unwrap();
    let before = measure(&m, "uv0").unwrap();
    let pin: Vec<HalfEdgeId> = m
        .faces()
        .take(3)
        .flat_map(|f| m.face_halfedges(f).collect::<Vec<_>>())
        .collect();
    set_pins(&mut m, "uv0", &pin, true);
    let held: Vec<[f32; 2]> = pin.iter().map(|&h| uv_at(&m, "uv0", h)).collect();
    let mut a = m.clone();
    let r = relax(&mut a, &RelaxOptions::default()).unwrap();
    assert!(r.islands >= 1 && r.free_points > 0);
    let after = measure(&a, "uv0").unwrap();
    assert_eq!(after.flipped, before.flipped);
    assert!(
        after.l2_stretch < before.l2_stretch - 1e-3,
        "{} -> {}",
        before.l2_stretch,
        after.l2_stretch
    );
    for (h, v) in pin.iter().zip(&held) {
        assert_eq!(uv_at(&a, "uv0", *h), *v);
    }
    // Deterministic.
    let mut b = m.clone();
    relax(&mut b, &RelaxOptions::default()).unwrap();
    assert_eq!(a, b);
    // Only the given faces move.
    let mut c = m.clone();
    let some: Vec<FaceId> = c.faces().skip(40).take(10).collect();
    let keep: Vec<HalfEdgeId> = c
        .faces()
        .filter(|f| !some.contains(f))
        .flat_map(|f| c.face_halfedges(f).collect::<Vec<_>>())
        .filter(|&h| {
            // Corners whose vertex touches no selected face.
            let v = c.from_vertex(h);
            !some
                .iter()
                .any(|&f| c.face_halfedges(f).any(|g| c.from_vertex(g) == v))
        })
        .collect();
    let kept: Vec<[f32; 2]> = keep.iter().map(|&h| uv_at(&c, "uv0", h)).collect();
    relax(
        &mut c,
        &RelaxOptions {
            faces: Some(some),
            ..Default::default()
        },
    )
    .unwrap();
    for (h, v) in keep.iter().zip(&kept) {
        assert_eq!(uv_at(&c, "uv0", *h), *v);
    }
}

#[test]
fn relax_rejects_bad_input() {
    let mut m = Mesh::cube(1.0);
    assert!(matches!(
        relax(
            &mut m,
            &RelaxOptions {
                layer: "uv5".into(),
                ..Default::default()
            }
        ),
        Err(UvError::MissingLayer(_))
    ));
    assert!(matches!(
        relax(
            &mut m,
            &RelaxOptions {
                iterations: 0,
                ..Default::default()
            }
        ),
        Err(UvError::InvalidOption(_))
    ));
    // A cube's primitive UVs are already isometric: relax keeps them close.
    let before = measure(&m, "uv0").unwrap();
    relax(&mut m, &RelaxOptions::default()).unwrap();
    let after = measure(&m, "uv0").unwrap();
    assert!(after.l2_stretch <= before.l2_stretch + 1e-6);
    assert_eq!(after.flipped, 0);
}

#[test]
fn mirrored_pinned_chart_stays_consistently_mirrored() {
    let (mut m, _) = tube();
    unwrap(&mut m, &seams_opts()).unwrap();
    // Mirror every UV (u -> 1 - u): the chart is now clockwise.
    {
        let uv = m
            .attr_mut(AttrDomain::Corner, "uv0")
            .unwrap()
            .as_vec2_mut()
            .unwrap();
        for p in uv.iter_mut() {
            p[0] = 1.0 - p[0];
        }
    }
    let tris = measure(&m, "uv0").unwrap().triangles;
    assert_eq!(measure(&m, "uv0").unwrap().flipped, tris);
    let pins = bottom_corners(&m);
    set_pins(&mut m, "uv0", &pins, true);
    let before: Vec<[f32; 2]> = pins.iter().map(|&h| uv_at(&m, "uv0", h)).collect();
    unwrap(&mut m, &seams_opts()).unwrap();
    for (h, b) in pins.iter().zip(&before) {
        assert_eq!(uv_at(&m, "uv0", *h), *b);
    }
    // Every triangle mirrored the same way: no folds inside the chart.
    assert_eq!(measure(&m, "uv0").unwrap().flipped, tris);
}

#[test]
fn lightmap_pack_keeps_padding_and_leaves_uv0() {
    use super::tests::chart_gaps;
    for islands in [
        LightmapIslands::Auto,
        LightmapIslands::Faces,
        LightmapIslands::Seams,
    ] {
        let mut m = mechanical();
        unwrap(&mut m, &UnwrapOptions::default()).unwrap();
        let uv0 = m.attr(AttrDomain::Corner, "uv0").unwrap().clone();
        let opts = LightmapOptions {
            resolution: 256,
            padding_px: 4.0,
            islands,
            ..Default::default()
        };
        let r = lightmap_pack(&mut m, &opts).unwrap();
        assert_eq!(
            m.attr(AttrDomain::Corner, "uv0").unwrap(),
            &uv0,
            "{islands:?}"
        );
        let met = measure(&m, "uv1").unwrap();
        assert_eq!(met.flipped, 0, "{islands:?}");
        assert_eq!(met.overlap, 0.0, "{islands:?}");
        assert_eq!(met.out_of_bounds, 0, "{islands:?}");
        assert!(
            (r.padding_px - 4.0).abs() < 1e-3,
            "{islands:?}: {}",
            r.padding_px
        );
        let (gap, border) = chart_gaps(&m, "uv1");
        let want = 4.0 / 256.0;
        assert!(gap > want * 0.999, "{islands:?}: charts {gap} apart");
        assert!(border >= want * 0.999, "{islands:?}: border {border}");
        if islands == LightmapIslands::Faces {
            assert_eq!(r.unwrap.charts, m.num_faces());
        }
    }
    let mut m = Mesh::cube(1.0);
    for bad in [
        LightmapOptions {
            resolution: 8,
            ..Default::default()
        },
        LightmapOptions {
            padding_px: -1.0,
            ..Default::default()
        },
        LightmapOptions {
            padding_px: 64.0,
            resolution: 64,
            ..Default::default()
        },
    ] {
        assert!(matches!(
            lightmap_pack(&mut m, &bad),
            Err(UvError::InvalidOption(_))
        ));
    }
}
