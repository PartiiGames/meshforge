use super::*;
use crate::ops::{bevel_edges, edges_by_angle};

fn bevel(w: f32, seg: u32, angle: Option<f32>) -> ModifierKind {
    ModifierKind::Bevel {
        width: w,
        segments: seg,
        profile: 0.5,
        angle_deg: angle,
        width_mode: WidthMode::Offset,
        clamp: true,
        harden_normals: false,
    }
}

fn arr(count: u32, offset: Vec3) -> ModifierKind {
    ModifierKind::Array {
        count,
        offset: Some(offset),
        axis: None,
        angle_deg: None,
        center: None,
        merge_distance: 0.0,
        count2: None,
        offset2: None,
        count3: None,
        offset3: None,
        rotate_copies: None,
    }
}

#[test]
fn evaluate_equals_ops_in_order() {
    let base = Mesh::cube(2.0);
    let mut st = ModifierStack::new();
    st.push(bevel(0.1, 2, Some(30.0)));
    st.push(ModifierKind::Mirror {
        axis: ModAxis::X,
        merge_distance: 1e-4,
    });
    st.push(arr(3, [5.0, 0.0, 0.0]));
    st.push(ModifierKind::Solidify {
        thickness: 0.05,
        offset: -1.0,
        even_thickness: false,
        fill_rim: true,
    });
    st.push(ModifierKind::Transform {
        translate: [0.0, 1.0, 0.0],
        rotate_deg: [0.0, 90.0, 0.0],
        scale: [2.0; 3],
    });
    st.push(ModifierKind::Subdivide { levels: 1 });
    st.push(ModifierKind::Merge { distance: 1e-5 });
    let ev = st.evaluate(&base);
    assert!(
        ev.stages.iter().all(|s| s.error.is_none()),
        "{:?}",
        ev.stages
    );
    // The same ops by hand.
    let mut m = base.clone();
    let e = edges_by_angle(&m, 30.0);
    bevel_edges(&mut m, &e, 0.1, 2, 0.5, &BevelOptions::default()).unwrap();
    ops::mirror(&mut m, &ops::MirrorOptions::new(ops::Axis::X, 1e-4));
    array(&mut m, &ArrayOptions::linear(3, [5.0, 0.0, 0.0])).unwrap();
    solidify(
        &mut m,
        &SolidifyOptions {
            thickness: 0.05,
            ..Default::default()
        },
    )
    .unwrap();
    let r = euler_xyz_deg([0.0, 90.0, 0.0]);
    for p in m.positions_mut() {
        *p = add(
            mat3_apply(&r, [p[0] * 2.0, p[1] * 2.0, p[2] * 2.0]),
            [0.0, 1.0, 0.0],
        );
    }
    ops::subdivide_catmull_clark(&mut m, 1);
    ops::merge_by_distance(&mut m, 1e-5);
    strip_normals(&mut m);
    assert_eq!(*ev.mesh, m);
    for (s, k) in ev.stages.iter().zip(st.entries()) {
        assert!(k.kind.predict_faces(&base).is_some());
        assert!(!s.cached);
    }
}

#[test]
fn cache_reuses_prefix_and_tracks_edits() {
    let mut base = Mesh::cube(2.0);
    let mut st = ModifierStack::new();
    st.push(bevel(0.1, 3, None));
    st.push(arr(2, [3.0, 0.0, 0.0]));
    st.push(ModifierKind::Subdivide { levels: 1 });
    let a = st.evaluate(&base);
    let b = st.evaluate(&base);
    assert!(b.stages.iter().all(|s| s.cached));
    assert!(Arc::ptr_eq(&a.mesh, &b.mesh));
    // Change stage 2: stage 1 cached, 2 and 3 recomputed.
    st.entries_mut()[1].kind = arr(3, [3.0, 0.0, 0.0]);
    let c = st.evaluate(&base);
    assert_eq!(
        c.stages.iter().map(|s| s.cached).collect::<Vec<_>>(),
        [true, false, false]
    );
    // 90 quads and 8 triangles per bevelled cube; subdivision splits an n-gon into n.
    assert_eq!(c.mesh.num_faces(), (90 * 4 + 8 * 3) * 3);
    // Disable stage 1: everything after recomputes on the raw cube.
    st.entries_mut()[0].enabled = false;
    let d = st.evaluate(&base);
    assert_eq!(d.mesh.num_faces(), 6 * 3 * 4);
    assert!(!d.stages[0].enabled);
    // Re-enable: back to the cached results.
    st.entries_mut()[0].enabled = true;
    let e = st.evaluate(&base);
    assert!(e.stages.iter().all(|s| s.cached));
    assert_eq!(*e.mesh, *c.mesh);
    // Editing the base invalidates everything.
    base.positions_mut()[0][0] -= 0.5;
    let f = st.evaluate(&base);
    assert!(f.stages.iter().all(|s| !s.cached));
    assert_ne!(*f.mesh, *c.mesh);
    // Move: order matters and keys follow content.
    st.move_entry(2, 0);
    let g = st.evaluate(&base);
    assert_eq!(st.entries()[0].kind.type_name(), "subdivide");
    assert!(g.stages.iter().all(|s| !s.cached));
}

#[test]
fn failing_stage_passes_through() {
    let base = Mesh::grid(2, 2, 1.0, 1.0);
    let mut st = ModifierStack::new();
    st.push(ModifierKind::Merge { distance: -1.0 });
    st.push(bevel(0.1, 1, Some(30.0)));
    st.push(arr(2, [2.0, 0.0, 0.0]));
    let ev = st.evaluate(&base);
    assert!(ev.stages[0].error.as_deref().unwrap().contains("distance"));
    assert_eq!(ev.stages[1].warnings.len(), 1, "{:?}", ev.stages[1]);
    assert_eq!(ev.mesh.num_faces(), 8);
}

#[test]
fn apply_entry_and_all() {
    let mut base = Mesh::cube(2.0);
    let mut st = ModifierStack::new();
    st.push(arr(2, [3.0, 0.0, 0.0]));
    st.push(bevel(0.1, 1, None));
    let full = st.evaluate(&base).mesh;
    let mut b2 = base.clone();
    let mut st2 = st.clone();
    st2.apply_all(&mut b2);
    assert!(st2.is_empty());
    assert_eq!(b2, *full);
    st.apply_entry(&mut base, 0).unwrap();
    assert_eq!(base.num_faces(), 12);
    assert_eq!(st.len(), 1);
    assert_eq!(*st.evaluate(&base).mesh, *full);
}

#[test]
fn negative_scale_keeps_faces_outward() {
    let base = Mesh::cube(2.0);
    let mut st = ModifierStack::new();
    st.push(ModifierKind::Transform {
        translate: [0.0; 3],
        rotate_deg: [0.0; 3],
        scale: [-1.0, 1.0, 1.0],
    });
    let ev = st.evaluate(&base);
    for f in ev.mesh.faces() {
        let n = ev.mesh.face_normal(f);
        let c = ev.mesh.face_centroid(f);
        assert!(crate::math::dot(n, c) > 0.0);
    }
}

#[test]
fn validate_names_fields() {
    assert_eq!(bevel(-1.0, 1, None).validate().unwrap_err().field, "width");
    assert_eq!(
        bevel(1.0, 0, None).validate().unwrap_err().field,
        "segments"
    );
    let a = ModifierKind::Array {
        count: 3,
        offset: Some([1.0, 0.0, 0.0]),
        axis: Some(AxisArg::Named(ModAxis::Z)),
        angle_deg: None,
        center: None,
        merge_distance: 0.0,
        count2: None,
        offset2: None,
        count3: None,
        offset3: None,
        rotate_copies: None,
    };
    assert_eq!(a.validate().unwrap_err().field, "offset");
    assert_eq!(
        ModifierKind::Subdivide { levels: 9 }
            .validate()
            .unwrap_err()
            .field,
        "levels"
    );
}

#[cfg(feature = "command")]
#[test]
fn json_roundtrip() {
    let mut st = ModifierStack::new();
    st.push(bevel(0.02, 3, Some(30.0)));
    st.push(ModifierKind::Array {
        count: 8,
        offset: None,
        axis: Some(AxisArg::Named(ModAxis::Y)),
        angle_deg: Some(360.0),
        center: Some([0.0, 0.0, 1.0]),
        merge_distance: 0.0,
        count2: None,
        offset2: None,
        count3: None,
        offset3: None,
        rotate_copies: None,
    });
    st.push(ModifierKind::Mirror {
        axis: ModAxis::Z,
        merge_distance: 1e-4,
    });
    st.entries_mut()[2].enabled = false;
    let s = serde_json::to_string(st.entries()).unwrap();
    assert!(
        s.contains(r#""type":"bevel""#) && s.contains(r#""enabled":false"#),
        "{s}"
    );
    let back: Vec<ModifierEntry> = serde_json::from_str(&s).unwrap();
    assert_eq!(ModifierStack::from_entries(back), st);
    // Defaults and unknown fields.
    let e: ModifierEntry = serde_json::from_str(r#"{"type":"bevel","width":0.1}"#).unwrap();
    assert_eq!(e, ModifierEntry::new(bevel(0.1, 1, None)));
    assert!(
        serde_json::from_str::<ModifierEntry>(r#"{"type":"bevel","width":0.1,"segs":2}"#).is_err()
    );
    let e: ModifierEntry =
        serde_json::from_str(r#"{"type":"array","count":4,"axis":[0,0,1],"angle_deg":90}"#)
            .unwrap();
    assert!(e.kind.validate().is_ok());
}

/// A position-only stage shares its (shared) input's topology, layers and
/// seams (copy-on-write), and writing to either side later never shows on
/// the other.
#[test]
fn position_only_stage_shares_topology() {
    use crate::attr::{AttrDomain, AttrKind, UV0};
    use crate::cow::CowVec;
    let mut base = Mesh::cube(2.0);
    base.add_attr(AttrDomain::Corner, UV0, AttrKind::Vec2);
    let e0 = base.edges().next().unwrap();
    base.set_seam(e0, true);
    let mut st = ModifierStack::new();
    st.push(ModifierKind::Transform {
        translate: [1.0, 0.0, 0.0],
        rotate_deg: [0.0, 0.0, 30.0],
        scale: [1.0, 2.0, 1.0],
    });
    // An owned base is copied by its first stage, as before.
    let ev = st.evaluate(&base);
    assert!(!CowVec::ptr_eq(&ev.mesh.he, &base.he));
    let owned = mesh_content_hash(&ev.mesh);
    // A shared base (as a command session keeps it) is not.
    base.share();
    st.clear_cache();
    let ev = st.evaluate(&base);
    assert_eq!(mesh_content_hash(&ev.mesh), owned);
    let out = &*ev.mesh;
    assert!(CowVec::ptr_eq(&out.he, &base.he));
    assert!(CowVec::ptr_eq(&out.v_he, &base.v_he));
    assert!(CowVec::ptr_eq(&out.f_he, &base.f_he));
    assert!(CowVec::ptr_eq(&out.seams, &base.seams));
    assert!(core::ptr::eq(
        out.attr(AttrDomain::Corner, UV0).unwrap(),
        base.attr(AttrDomain::Corner, UV0).unwrap()
    ));
    assert_ne!(out.positions(), base.positions());

    // Writes after the share stay on their own side.
    let before = mesh_content_hash(&base);
    let snap = base.clone();
    let mut edited = (*ev.mesh).clone();
    crate::ops::subdivide_catmull_clark(&mut edited, 1);
    if let Some(crate::attr::AttrData::Vec2(uv)) = edited.attr_mut(AttrDomain::Corner, UV0) {
        uv[0] = [0.5, 0.5];
    }
    edited.set_seam(e0, false);
    assert_eq!(mesh_content_hash(&base), before);
    assert_eq!(base, snap);
    assert!(edited.num_faces() > base.num_faces());
    // Editing the base leaves the cached stage alone.
    let stage = mesh_content_hash(&ev.mesh);
    base.add_vertex([9.0, 9.0, 9.0]);
    base.set_seam(e0, false);
    assert_eq!(mesh_content_hash(&ev.mesh), stage);
    assert!(!CowVec::ptr_eq(&ev.mesh.v_he, &base.v_he));

    // unshare: same values, own arrays.
    let mut own = (*ev.mesh).clone();
    assert!(CowVec::ptr_eq(&own.he, &ev.mesh.he));
    own.unshare();
    assert!(!CowVec::ptr_eq(&own.he, &ev.mesh.he));
    assert!(!CowVec::ptr_eq(&own.seams, &ev.mesh.seams));
    assert!(!core::ptr::eq(
        own.attr(AttrDomain::Corner, UV0).unwrap(),
        ev.mesh.attr(AttrDomain::Corner, UV0).unwrap()
    ));
    assert_eq!(own, *ev.mesh);
}
