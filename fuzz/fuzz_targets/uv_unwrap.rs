//! UV unwrap + pack of small meshes (primitives, transformed, optionally
//! partly extruded, or arbitrary polygon soups) with arbitrary options and
//! seams. Checks on success: positions and topology unchanged, the mesh
//! validates, every corner UV is finite and inside the unit square, and no
//! more triangles are flipped than the report admits. Optionally with
//! marked seams on the mesh, then pins and a re-unwrap (pinned UVs must
//! stay bit for bit, every UV finite), a relax (finite, pins kept, no
//! new flipped triangles), then a stitch and an align (pins kept bit for
//! bit).
#![no_main]

mod common;

use common::{any_primitive, check_mesh, subset, transform, Bytes};
use libfuzzer_sys::fuzz_target;
use meshforge::attr::AttrDomain;
use meshforge::ops::extrude_faces;
use meshforge::uv::{
    align, lightmap_pack, measure, relax, set_pins, stitch, unwrap, AlignAxis, AlignMode,
    ChartMode, Flatten, LightmapIslands, LightmapOptions, PackRotation, RelaxOptions,
    StitchOptions, UnwrapOptions, UvQuality,
};
use meshforge::{EdgeId, FaceId, HalfEdgeId, Mesh};

fuzz_target!(|data: &[u8]| {
    let mut b = Bytes::new(data);
    let flags = b.u8();
    let mut m = if flags & 1 != 0 {
        let n = 3 + b.below(30);
        let pos: Vec<[f32; 3]> = (0..n)
            .map(|_| {
                [
                    b.finite_in(-1.0, 1.0),
                    b.finite_in(-1.0, 1.0),
                    b.finite_in(-1.0, 1.0),
                ]
            })
            .collect();
        let faces: Vec<Vec<u32>> = (0..1 + b.below(40))
            .map(|_| (0..3 + b.below(3)).map(|_| b.below(n) as u32).collect())
            .collect();
        match Mesh::from_polygons(&pos, &faces) {
            Ok(m) => m,
            Err(_) => return,
        }
    } else {
        let mut m = any_primitive(&mut b);
        transform(&mut m, &mut b);
        if flags & 2 != 0 {
            let faces: Vec<FaceId> = m.faces().collect();
            let sel: Vec<FaceId> = subset(&mut b, faces.len())
                .into_iter()
                .map(|i| faces[i])
                .collect();
            let _ = extrude_faces(&mut m, &sel, b.finite_in(-0.5, 0.5));
        }
        m
    };
    let edges: Vec<EdgeId> = m.edges().collect();
    if flags & 128 != 0 {
        for i in subset(&mut b, edges.len()) {
            m.set_seam(edges[i], true);
        }
    }
    let opts = UnwrapOptions {
        layer: if flags & 4 != 0 {
            "uv1".into()
        } else {
            "uv0".into()
        },
        charts: [ChartMode::Auto, ChartMode::Seams, ChartMode::Project][b.below(3)],
        seams: subset(&mut b, edges.len())
            .into_iter()
            .map(|i| edges[i])
            .collect(),
        keep_existing_seams: flags & 8 != 0,
        max_deviation_deg: b.f32_in(0.0, 90.0),
        flatten: if flags & 16 != 0 {
            Flatten::Conformal
        } else {
            Flatten::Isometric
        },
        arap_iterations: b.below(24) as u32,
        // The full range the API allows (packing time is bounded since
        // uv-pack-margin).
        margin: b.f32_in(0.0, 0.2),
        rotation: [
            PackRotation::None,
            PackRotation::Ninety,
            PackRotation::Arbitrary,
        ][b.below(3)],
        angle_limit_deg: b.f32_in(0.0, 180.0),
        area_weight: b.f32_in(0.0, 1.0),
        quality: if flags & 32 != 0 {
            UvQuality::High
        } else {
            UvQuality::Standard
        },
        ..Default::default()
    };
    let before = m.clone();
    let Ok(rep) = unwrap(&mut m, &opts) else {
        assert!(m == before, "unwrap failed but changed the mesh");
        return;
    };
    check_mesh(&m, "unwrapped");
    assert_eq!(m.positions(), before.positions(), "unwrap moved vertices");
    assert_eq!(
        (m.num_vertices(), m.num_edges(), m.num_faces()),
        (
            before.num_vertices(),
            before.num_edges(),
            before.num_faces()
        ),
        "unwrap changed the topology"
    );
    let uv = m
        .attr(AttrDomain::Corner, &opts.layer)
        .and_then(|a| a.as_vec2())
        .expect("unwrap wrote a Vec2 corner layer");
    const EPS: f32 = 1e-4;
    for f in m.faces() {
        for h in m.face_halfedges(f) {
            let t = uv[h.index()];
            assert!(
                t.iter()
                    .all(|x| x.is_finite() && *x >= -EPS && *x <= 1.0 + EPS),
                "corner {} has UV {t:?} outside the unit square",
                h.index()
            );
        }
    }
    let met = measure(&m, &opts.layer).expect("metrics on the written layer");
    assert!(
        met.flipped <= rep.flipped,
        "{} flipped triangles, report says {}",
        met.flipped,
        rep.flipped
    );

    // Lightmap UVs into uv2: inside the unit square, no more flips than
    // reported, uv0/uv1 untouched.
    {
        let before = m.clone();
        let lm = LightmapOptions {
            layer: "uv2".into(),
            resolution: 16 + b.below(2048) as u32,
            padding_px: b.f32_in(0.0, 8.0),
            islands: [
                LightmapIslands::Auto,
                LightmapIslands::Faces,
                LightmapIslands::Seams,
            ][b.below(3)],
            ..Default::default()
        };
        if let Ok(r) = lightmap_pack(&mut m, &lm) {
            check_mesh(&m, "lightmapped");
            assert_eq!(
                m.attr(AttrDomain::Corner, &opts.layer),
                before.attr(AttrDomain::Corner, &opts.layer),
                "lightmap_pack changed the unwrap layer"
            );
            let uv2 = m
                .attr(AttrDomain::Corner, "uv2")
                .and_then(|a| a.as_vec2())
                .expect("uv2");
            for f in m.faces() {
                for h in m.face_halfedges(f) {
                    let t = uv2[h.index()];
                    assert!(t
                        .iter()
                        .all(|x| x.is_finite() && *x >= -EPS && *x <= 1.0 + EPS));
                }
            }
            let q = measure(&m, "uv2").expect("uv2 metrics");
            assert!(q.flipped <= r.unwrap.flipped);
            m.remove_attr(AttrDomain::Corner, "uv2");
        } else {
            assert!(m == before, "lightmap_pack failed but changed the mesh");
        }
    }
    // Stitch some edges, then rotate islands to the axes: no panic, every
    // UV finite, topology unchanged.
    {
        let mut st = m.clone();
        let edges: Vec<EdgeId> = st.edges().collect();
        let pick: Vec<EdgeId> = subset(&mut b, edges.len())
            .into_iter()
            .map(|i| edges[i])
            .collect();
        let so = StitchOptions {
            layer: opts.layer.clone(),
            snap_islands: b.u8() & 1 == 0,
            clear_seams: true,
        };
        stitch(&mut st, &pick, &so).expect("stitch of an existing layer");
        align(
            &mut st,
            &opts.layer,
            AlignMode::Rotate,
            AlignAxis::Auto,
            None,
        )
        .expect("align");
        check_mesh(&st, "stitched");
        let uv = st
            .attr(AttrDomain::Corner, &opts.layer)
            .and_then(|a| a.as_vec2())
            .expect("layer");
        assert!(st
            .faces()
            .flat_map(|f| st.face_halfedges(f))
            .all(|h| uv[h.index()].iter().all(|x| x.is_finite())));
    }
    if flags & 64 == 0 {
        return;
    }
    // Pin some corners, re-unwrap: pinned UVs stay exactly.
    let corners: Vec<HalfEdgeId> = m.faces().flat_map(|f| m.face_halfedges(f)).collect();
    let pins: Vec<HalfEdgeId> = subset(&mut b, corners.len())
        .into_iter()
        .map(|i| corners[i])
        .collect();
    set_pins(&mut m, &opts.layer, &pins, true);
    let get = |m: &Mesh, h: HalfEdgeId| -> [u32; 2] {
        m.attr(AttrDomain::Corner, &opts.layer)
            .and_then(|a| a.as_vec2())
            .expect("layer")[h.index()]
        .map(f32::to_bits)
    };
    let held: Vec<[u32; 2]> = pins.iter().map(|&h| get(&m, h)).collect();
    unwrap(&mut m, &opts).expect("the same options worked before");
    check_mesh(&m, "re-unwrapped with pins");
    let finite = |m: &Mesh| {
        let uv = m
            .attr(AttrDomain::Corner, &opts.layer)
            .and_then(|a| a.as_vec2())
            .expect("layer");
        m.faces()
            .flat_map(|f| m.face_halfedges(f))
            .all(|h| uv[h.index()].iter().all(|x| x.is_finite()))
    };
    assert!(finite(&m), "non-finite UV after a pinned unwrap");
    for (h, v) in pins.iter().zip(&held) {
        assert_eq!(get(&m, *h), *v, "pinned corner {} moved", h.index());
    }
    // Relax: finite, pins kept, no new flipped triangles.
    let flipped = measure(&m, &opts.layer).expect("layer").flipped;
    relax(
        &mut m,
        &RelaxOptions {
            layer: opts.layer.clone(),
            iterations: 1 + b.below(30) as u32,
            faces: None,
        },
    )
    .expect("relax of an existing layer");
    check_mesh(&m, "relaxed");
    assert!(finite(&m), "non-finite UV after relax");
    for (h, v) in pins.iter().zip(&held) {
        assert_eq!(get(&m, *h), *v, "relax moved pinned corner {}", h.index());
    }
    let after = measure(&m, &opts.layer).expect("layer").flipped;
    assert!(
        after <= flipped,
        "relax flipped triangles: {flipped} -> {after}"
    );
    // Stitch and align respect pins: pinned corners stay bit for bit.
    let edges: Vec<EdgeId> = m.edges().collect();
    let pick: Vec<EdgeId> = subset(&mut b, edges.len())
        .into_iter()
        .map(|i| edges[i])
        .collect();
    let so = StitchOptions {
        layer: opts.layer.clone(),
        snap_islands: b.u8() & 1 == 0,
        clear_seams: b.u8() & 1 == 0,
    };
    stitch(&mut m, &pick, &so).expect("stitch of an existing layer");
    let faces: Vec<_> = m.faces().collect();
    let some: Vec<_> = subset(&mut b, faces.len())
        .into_iter()
        .map(|i| faces[i])
        .collect();
    for (mode, sel) in [
        (AlignMode::Rotate, None),
        (AlignMode::Straighten, Some(&some[..])),
    ] {
        align(&mut m, &opts.layer, mode, AlignAxis::Auto, sel).expect("align");
    }
    check_mesh(&m, "stitched and aligned with pins");
    assert!(finite(&m), "non-finite UV after stitch / align");
    for (h, v) in pins.iter().zip(&held) {
        assert_eq!(
            get(&m, *h),
            *v,
            "stitch / align moved pinned corner {}",
            h.index()
        );
    }
});
