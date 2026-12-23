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
    m.discard_attr(AttrDomain::Corner, "uv0");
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
    m.discard_attr(AttrDomain::Corner, "uv0");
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
    m.discard_attr(AttrDomain::Corner, "uv0");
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

#[test]
fn stitch_joins_islands_exactly() {
    // A grid cut down the middle into two islands, then stitched back.
    let mut m = Mesh::grid(6, 4, 3.0, 2.0);
    m.discard_attr(AttrDomain::Corner, "uv0");
    let cut: Vec<EdgeId> = m
        .edges()
        .filter(|&e| {
            let (a, b) = m.edge_vertices(e);
            m.position(a)[0].abs() < 1e-6 && m.position(b)[0].abs() < 1e-6 && !m.is_boundary_edge(e)
        })
        .collect();
    assert!(!cut.is_empty());
    for &e in &cut {
        m.set_seam(e, true);
    }
    unwrap(&mut m, &seams_opts()).unwrap();
    assert_eq!(measure(&m, "uv0").unwrap().charts, 2);
    for snap in [true, false] {
        let mut a = m.clone();
        let r = stitch(
            &mut a,
            &cut,
            &StitchOptions {
                snap_islands: snap,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(r.stitched_edges, cut.len(), "snap {snap}");
        let left = seams_from_layer(&a, "uv0");
        for e in &cut {
            assert!(!left.contains(e), "snap {snap}: edge still a seam");
            assert!(!a.is_seam(*e));
        }
        let met = measure(&a, "uv0").unwrap();
        assert_eq!(met.charts, 1);
        assert_eq!(met.flipped, 0, "snap {snap}");
        if snap {
            assert_eq!(r.moved_islands, 1);
            assert!(met.max_stretch < 1.01, "{met:?}");
        }
        // Deterministic.
        let mut b = m.clone();
        stitch(
            &mut b,
            &cut,
            &StitchOptions {
                snap_islands: snap,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(a, b);
    }
    // Missing layer / dead edge.
    let mut c = Mesh::cube(1.0);
    assert!(stitch(
        &mut c,
        &[],
        &StitchOptions {
            layer: "uv4".into(),
            ..Default::default()
        }
    )
    .is_err());
}

/// A 2 x 2 grid cut at every interior edge (4 one-face islands) and the
/// two interior edges of the face at the origin's lower left.
fn grid_four_islands() -> (Mesh, FaceId, Vec<EdgeId>) {
    let mut m = Mesh::grid(2, 2, 2.0, 2.0);
    m.discard_attr(AttrDomain::Corner, "uv0");
    let inner: Vec<EdgeId> = m.edges().filter(|&e| !m.is_boundary_edge(e)).collect();
    for &e in &inner {
        m.set_seam(e, true);
    }
    unwrap(&mut m, &seams_opts()).unwrap();
    assert_eq!(measure(&m, "uv0").unwrap().charts, 4);
    let f0 = m
        .faces()
        .find(|&f| {
            m.face_vertices(f)
                .all(|v| m.position(v)[0] <= 0.0 && m.position(v)[1] <= 0.0)
        })
        .unwrap();
    let edges: Vec<EdgeId> = m
        .face_halfedges(f0)
        .map(|h| h.edge())
        .filter(|e| inner.contains(e))
        .collect();
    assert_eq!(edges.len(), 2);
    (m, f0, edges)
}

#[test]
fn stitch_three_islands_at_a_vertex_stay_closed() {
    // Face 0 stitched to both neighbours: the centre vertex joins three
    // islands; the first edge stitched must not reopen.
    for snap in [true, false] {
        let (mut m, _, edges) = grid_four_islands();
        let r = stitch(
            &mut m,
            &edges,
            &StitchOptions {
                snap_islands: snap,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(r.stitched_edges, 2, "snap {snap}");
        let left = seams_from_layer(&m, "uv0");
        for e in &edges {
            assert!(!left.contains(e), "snap {snap}: edge torn");
        }
        let met = measure(&m, "uv0").unwrap();
        // The three stitched faces, and the diagonal one alone.
        assert_eq!(met.charts, 2, "snap {snap}: {met:?} {r:?}");
        if snap {
            // Without snapping, the merged points of islands packed far
            // apart may fold faces: only the snapped result is flip-free.
            assert_eq!(met.flipped, 0);
        }
        // The reversed edge order also closes both edges.
        let (mut b, _, mut rev) = grid_four_islands();
        rev.reverse();
        stitch(
            &mut b,
            &rev,
            &StitchOptions {
                snap_islands: snap,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            measure(&b, "uv0").unwrap().charts,
            2,
            "snap {snap} reversed"
        );
    }
}

#[test]
fn stitch_keeps_pinned_corners() {
    for snap in [true, false] {
        let (mut m, f0, edges) = grid_four_islands();
        let pins: Vec<HalfEdgeId> = m.face_halfedges(f0).collect();
        set_pins(&mut m, "uv0", &pins, true);
        let held: Vec<[f32; 2]> = pins.iter().map(|&h| uv_at(&m, "uv0", h)).collect();
        let r = stitch(
            &mut m,
            &edges,
            &StitchOptions {
                snap_islands: snap,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(r.pin_conflicts, 0);
        for (h, v) in pins.iter().zip(&held) {
            assert_eq!(uv_at(&m, "uv0", *h).map(f32::to_bits), v.map(f32::to_bits));
        }
        // The neighbours came to the pinned face: both edges closed.
        assert_eq!(measure(&m, "uv0").unwrap().charts, 2, "snap {snap}");
        if snap {
            assert_eq!(r.moved_islands, 2);
        }
    }
    // Two pinned islands with different UVs at the stitched points: pins
    // win, the points stay open and are reported.
    let (mut m, _, edges) = grid_four_islands();
    let all: Vec<HalfEdgeId> = m
        .faces()
        .flat_map(|f| m.face_halfedges(f).collect::<Vec<_>>())
        .collect();
    set_pins(&mut m, "uv0", &all, true);
    let before = m.clone();
    let r = stitch(&mut m, &edges, &StitchOptions::default()).unwrap();
    assert_eq!(r.moved_islands, 0);
    assert!(r.pin_conflicts > 0);
    assert_eq!(
        m.attr(AttrDomain::Corner, "uv0"),
        before.attr(AttrDomain::Corner, "uv0")
    );
}

#[test]
fn relax_keeps_zero_area_triangles_bit_identical() {
    // A grid with planar UVs, one quad collapsed onto a line in UV (its
    // upper vertices moved down onto its lower ones' v), the rest
    // stretched: relax moves the free points but none of the collapsed
    // quad's corners.
    let mut m = Mesh::grid(4, 4, 2.0, 2.0);
    let target = m
        .faces()
        .find(|&f| {
            let c = m.face_vertices(f).fold([0.0f32; 2], |a, v| {
                let p = m.position(v);
                [a[0] + p[0] / 4.0, a[1] + p[1] / 4.0]
            });
            (c[0] - 0.25).abs() < 1e-6 && (c[1] - 0.25).abs() < 1e-6
        })
        .unwrap();
    let verts: Vec<_> = m.face_vertices(target).collect();
    let uv0: Vec<[f32; 2]> = m
        .attr(AttrDomain::Corner, "uv0")
        .unwrap()
        .as_vec2()
        .unwrap()
        .to_vec();
    let corners_at = |m: &Mesh, v| -> Vec<HalfEdgeId> {
        m.vertex_outgoing(v)
            .filter(|&c| m.face(c).is_some())
            .collect()
    };
    // The quad's lowest stored v among its corners (any one is fine).
    let vmin = m
        .face_halfedges(target)
        .map(|h| uv0[h.index()][1])
        .fold(f32::INFINITY, f32::min);
    let vmax = m
        .face_halfedges(target)
        .map(|h| uv0[h.index()][1])
        .fold(f32::NEG_INFINITY, f32::max);
    let ring: Vec<HalfEdgeId> = verts.iter().flat_map(|&v| corners_at(&m, v)).collect();
    {
        let uv = m
            .attr_mut(AttrDomain::Corner, "uv0")
            .unwrap()
            .as_vec2_mut()
            .unwrap();
        for h in &ring {
            if uv[h.index()][1] == vmax {
                uv[h.index()][1] = vmin;
            }
        }
    }
    let before = m.clone();
    let watched = ring;
    let r = relax(&mut m, &RelaxOptions::default()).unwrap();
    assert!(r.islands >= 1 && r.free_points > 0, "{r:?}");
    for &h in &watched {
        assert_eq!(
            uv_at(&m, "uv0", h).map(f32::to_bits),
            uv_at(&before, "uv0", h).map(f32::to_bits),
            "corner {h:?} moved"
        );
    }
    // Something else did move.
    assert_ne!(
        m.attr(AttrDomain::Corner, "uv0"),
        before.attr(AttrDomain::Corner, "uv0")
    );
}

#[test]
fn align_rotates_islands_to_axes_and_straightens() {
    let mut m = Mesh::cube(1.0);
    // Rotate every stored UV by 30 degrees about (0.5, 0.5).
    {
        let uv = m
            .attr_mut(AttrDomain::Corner, "uv0")
            .unwrap()
            .as_vec2_mut()
            .unwrap();
        let (c, s) = (30f32.to_radians().cos(), 30f32.to_radians().sin());
        for p in uv.iter_mut() {
            let a = [p[0] - 0.5, p[1] - 0.5];
            *p = [0.5 + c * a[0] - s * a[1], 0.5 + s * a[0] + c * a[1]];
        }
    }
    let r = align(&mut m, "uv0", AlignMode::Rotate, AlignAxis::Auto, None).unwrap();
    assert!(r.islands >= 1 && r.max_rotation_deg > 29.0, "{r:?}");
    let uv = m
        .attr(AttrDomain::Corner, "uv0")
        .unwrap()
        .as_vec2()
        .unwrap()
        .to_vec();
    for f in m.faces() {
        for h in m.face_halfedges(f) {
            let (p, q) = (uv[h.index()], uv[m.next(h).index()]);
            let (dx, dy) = ((q[0] - p[0]).abs(), (q[1] - p[1]).abs());
            assert!(
                dx.min(dy) < 1e-4 * dx.max(dy).max(1e-6),
                "edge not axis-aligned: {p:?} {q:?}"
            );
        }
    }
    // Straighten one face's corners onto a vertical line.
    let f = m.faces().next().unwrap();
    align(
        &mut m,
        "uv0",
        AlignMode::Straighten,
        AlignAxis::U,
        Some(&[f]),
    )
    .unwrap();
    let uv = m
        .attr(AttrDomain::Corner, "uv0")
        .unwrap()
        .as_vec2()
        .unwrap();
    let us: Vec<f32> = m.face_halfedges(f).map(|h| uv[h.index()][0]).collect();
    assert!(us.iter().all(|&u| u == us[0]), "{us:?}");
}

#[test]
fn texel_density_equalises_islands() {
    // Six cube faces, each its own island, scaled differently in UV.
    let mut m = Mesh::cube(1.0);
    let all: Vec<EdgeId> = m.edges().collect();
    for e in all {
        m.set_seam(e, true);
    }
    unwrap(&mut m, &seams_opts()).unwrap();
    let before = texel_density(&m, "uv0").unwrap();
    assert_eq!(before.islands.len(), 6);
    assert!(before.cv < 1e-3, "{before:?}");
    // Scale one island's UVs by 1/2 about its centre: cv grows.
    let f0 = m.faces().next().unwrap();
    let corners: Vec<_> = m.face_halfedges(f0).collect();
    {
        let uv = m
            .attr_mut(AttrDomain::Corner, "uv0")
            .unwrap()
            .as_vec2_mut()
            .unwrap();
        let c = corners.iter().fold([0.0f32; 2], |a, h| {
            [a[0] + uv[h.index()][0] / 4.0, a[1] + uv[h.index()][1] / 4.0]
        });
        for h in &corners {
            let p = uv[h.index()];
            uv[h.index()] = [c[0] + 0.5 * (p[0] - c[0]), c[1] + 0.5 * (p[1] - c[1])];
        }
    }
    let skewed = texel_density(&m, "uv0").unwrap();
    assert!(skewed.cv > 0.1);
    let after = set_texel_density(&mut [&mut m], "uv0", None).unwrap();
    assert!(after.cv < 1e-4, "{after:?}");
    // Set to a target: 512 texels per unit at 1024 = 0.5 UV units per unit.
    let set = set_texel_density(&mut [&mut m], "uv0", Some(0.5)).unwrap();
    assert!((set.mean - 0.5).abs() < 1e-5 && set.cv < 1e-4, "{set:?}");
    assert_eq!(measure(&m, "uv0").unwrap().flipped, 0);
    // Across two objects.
    let mut a = m.clone();
    let mut b = Mesh::cube(2.0);
    let set = set_texel_density(&mut [&mut a, &mut b], "uv0", Some(0.25)).unwrap();
    assert!(set.cv < 1e-4 && (set.mean - 0.25).abs() < 1e-5, "{set:?}");
    assert!(set_texel_density(&mut [&mut a], "uv0", Some(-1.0)).is_err());
}

#[test]
fn udim_tiles_hold_whole_islands() {
    let mut m = mechanical();
    unwrap(&mut m, &UnwrapOptions::default()).unwrap();
    let charts = measure(&m, "uv0").unwrap().charts;
    let density_before = texel_density(&m, "uv0").unwrap().mean;
    let r = pack_udim(
        &mut m,
        &UdimOptions {
            tiles: 4,
            margin: 0.01,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(r.islands, charts);
    assert_eq!(r.tiles.len(), 4.min(charts));
    assert_eq!(r.tiles.iter().map(|t| t.1).sum::<usize>(), charts);
    assert!(r.tiles.iter().all(|t| (1001..=1004).contains(&t.0)));
    // Every island inside one tile: all corners of a face in the same tile,
    // islands unchanged in count (no seam opened or closed), no flips.
    let uv = m
        .attr(AttrDomain::Corner, "uv0")
        .unwrap()
        .as_vec2()
        .unwrap();
    for f in m.faces() {
        let tiles: std::collections::BTreeSet<(i32, i32)> = m
            .face_halfedges(f)
            .map(|h| {
                let p = uv[h.index()];
                (
                    (p[0] - 1e-6).floor() as i32,
                    ((1.0 - p[1]) - 1e-6).floor() as i32,
                )
            })
            .collect();
        assert_eq!(tiles.len(), 1, "face {f:?} spans tiles {tiles:?}");
    }
    let met = measure(&m, "uv0").unwrap();
    assert_eq!(met.charts, charts);
    assert_eq!(met.flipped, 0);
    // One scale across every tile: the unwrap gave every island the same
    // density, so it still is (and every density is the scale times the
    // density before).
    let td = texel_density(&m, "uv0").unwrap();
    assert!(td.cv < 1e-3, "densities differ: cv {}", td.cv);
    assert!(
        (td.mean - r.scale * density_before).abs() < 1e-3 * td.mean,
        "{} vs {} x {density_before}",
        td.mean,
        r.scale
    );
    assert!(r.margin >= 0.01 - 1e-9 || !r.warnings.is_empty(), "{r:?}");
    // Keep: islands stay in the tile they are in.
    let r2 = pack_udim(
        &mut m,
        &UdimOptions {
            assign: UdimAssign::Keep,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        r2.tiles.iter().map(|t| t.0).collect::<Vec<_>>(),
        r.tiles.iter().map(|t| t.0).collect::<Vec<_>>()
    );
    assert!(pack_udim(
        &mut m,
        &UdimOptions {
            tiles: 0,
            ..Default::default()
        }
    )
    .is_err());
}

#[test]
fn texel_respects_pins_and_limits() {
    let mut m = Mesh::cube(1.0);
    let all: Vec<EdgeId> = m.edges().collect();
    for e in all {
        m.set_seam(e, true);
    }
    unwrap(&mut m, &seams_opts()).unwrap();
    let f0 = m.faces().next().unwrap();
    let pins: Vec<HalfEdgeId> = m.face_halfedges(f0).collect();
    set_pins(&mut m, "uv0", &pins, true);
    let held: Vec<[f32; 2]> = pins.iter().map(|&h| uv_at(&m, "uv0", h)).collect();
    let r = set_texel_density(&mut [&mut m], "uv0", Some(0.1)).unwrap();
    assert_eq!(r.pinned_islands, 1);
    for (h, v) in pins.iter().zip(&held) {
        assert_eq!(uv_at(&m, "uv0", *h), *v);
    }
    // A density that would leave the coordinate limit: error, unchanged.
    let before = m.clone();
    assert!(matches!(
        set_texel_density(&mut [&mut m], "uv0", Some(1e30)),
        Err(UvError::InvalidOption(_))
    ));
    assert_eq!(m, before);
}

#[test]
fn non_finite_uvs_are_rejected() {
    let mut m = Mesh::cube(1.0);
    let h = m.face_halfedges(m.faces().next().unwrap()).next().unwrap();
    m.attr_mut(AttrDomain::Corner, "uv0")
        .unwrap()
        .as_vec2_mut()
        .unwrap()[h.index()] = [f32::NAN, 0.0];
    let before = m.clone();
    let e: Vec<EdgeId> = m.edges().collect();
    assert!(matches!(
        stitch(&mut m, &e, &StitchOptions::default()),
        Err(UvError::NonFinite(_))
    ));
    assert!(matches!(
        align(&mut m, "uv0", AlignMode::Rotate, AlignAxis::Auto, None),
        Err(UvError::NonFinite(_))
    ));
    assert!(matches!(
        pack_udim(&mut m, &UdimOptions::default()),
        Err(UvError::NonFinite(_))
    ));
    assert!(matches!(
        set_texel_density(&mut [&mut m], "uv0", None),
        Err(UvError::NonFinite(_))
    ));
    assert!(matches!(
        texel_density(&m, "uv0"),
        Err(UvError::NonFinite(_))
    ));
    // Unchanged (NaN != NaN: compare bits).
    let bits = |m: &Mesh| -> Vec<[u32; 2]> {
        m.attr(AttrDomain::Corner, "uv0")
            .unwrap()
            .as_vec2()
            .unwrap()
            .iter()
            .map(|p| p.map(f32::to_bits))
            .collect()
    };
    assert_eq!(bits(&m), bits(&before));
}

#[test]
fn stitch_of_many_islands_is_fast_and_closes_all() {
    // 50 x 50 one-face islands (2,500), every interior edge stitched: the
    // union-find keeps this near linear (it was quadratic: ~2 s release).
    let mut m = Mesh::grid(50, 50, 5.0, 5.0);
    m.discard_attr(AttrDomain::Corner, "uv0");
    let inner: Vec<EdgeId> = m.edges().filter(|&e| !m.is_boundary_edge(e)).collect();
    for &e in &inner {
        m.set_seam(e, true);
    }
    unwrap(
        &mut m,
        &UnwrapOptions {
            charts: ChartMode::Seams,
            flatten: Flatten::Conformal,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(measure(&m, "uv0").unwrap().charts, 2500);
    let t = std::time::Instant::now();
    let r = stitch(&mut m, &inner, &StitchOptions::default()).unwrap();
    let dt = t.elapsed();
    assert_eq!(r.stitched_edges, inner.len());
    assert_eq!(r.moved_islands, 2499);
    let met = measure(&m, "uv0").unwrap();
    assert_eq!(met.charts, 1);
    assert_eq!(met.flipped, 0);
    // Generous even for a debug build on a loaded box.
    println!("STITCH2500 {dt:?}");
    assert!(dt.as_secs_f64() < 20.0, "stitch took {dt:?}");
}

#[test]
fn udim_keeps_relative_island_sizes() {
    // Six cube faces, one twice as large in UV as the others: packing over
    // two tiles keeps that ratio (one scale for every island and tile).
    let mut m = Mesh::cube(1.0);
    let all: Vec<EdgeId> = m.edges().collect();
    for e in all {
        m.set_seam(e, true);
    }
    unwrap(&mut m, &seams_opts()).unwrap();
    let f0 = m.faces().next().unwrap();
    let corners: Vec<_> = m.face_halfedges(f0).collect();
    {
        let uv = m
            .attr_mut(AttrDomain::Corner, "uv0")
            .unwrap()
            .as_vec2_mut()
            .unwrap();
        for h in &corners {
            let p = uv[h.index()];
            uv[h.index()] = [2.0 * p[0], 2.0 * p[1]];
        }
    }
    let before = texel_density(&m, "uv0").unwrap();
    let r = pack_udim(
        &mut m,
        &UdimOptions {
            tiles: 2,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(r.tiles.len(), 2);
    let after = texel_density(&m, "uv0").unwrap();
    for (a, b) in after.islands.iter().zip(&before.islands) {
        assert_eq!(a.first_face, b.first_face);
        assert!(
            (a.density - r.scale * b.density).abs() < 1e-4 * a.density,
            "{a:?} vs {b:?} x {}",
            r.scale
        );
    }
}
