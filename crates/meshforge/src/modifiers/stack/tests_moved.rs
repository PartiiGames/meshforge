//! Move-only stages run on positions alone (`StageMesh`): every stack must
//! give the same mesh, reports and errors as copying the whole mesh into
//! every stage (the stack before positions-only stages), which `reference`
//! rebuilds here.

use super::*;
use crate::attr::{AttrKind, TANGENT};
use crate::modifiers::{
    LatticeInterpolation, LatticeParams, LatticePoint, SimpleDeformMode, SimpleDeformParams,
    WaveParams,
};

/// The stack's stages one by one on a whole copy of their input, as
/// `evaluate` ran them before positions-only stages: the result and one
/// `(error, warnings, faces, vertices)` per entry.
#[allow(clippy::type_complexity)]
fn reference(
    st: &ModifierStack,
    base: &Mesh,
    n: usize,
) -> (Mesh, Vec<(Option<String>, Vec<String>, usize, usize)>) {
    let mut cur = base.clone();
    let mut rep = Vec::new();
    for e in &st.entries()[..n] {
        if !e.enabled {
            rep.push((None, Vec::new(), cur.num_faces(), cur.num_vertices()));
            continue;
        }
        let r = match st.weld_stage(&e.kind, &cur) {
            Some(r) => r,
            None => {
                let mut m = cur.clone();
                st.apply_kind(&e.kind, &mut m).map(|o| (Some(m), o))
            }
        };
        let (err, warn) = match r {
            Ok((Some(m), o)) => match check_stage(&e.kind, &m) {
                Ok(()) => {
                    cur = m;
                    (None, o.warnings)
                }
                Err(errs) => (Some(invalid_stage(&errs)), Vec::new()),
            },
            Ok((None, o)) => (None, o.warnings),
            Err(s) => (Some(s), Vec::new()),
        };
        rep.push((err, warn, cur.num_faces(), cur.num_vertices()));
    }
    (cur, rep)
}

fn bits(v: &[[f32; 3]]) -> Vec<[u32; 3]> {
    v.iter().map(|p| p.map(f32::to_bits)).collect()
}

/// `evaluate_view_until(n)` against the reference result `want` and
/// reports `rep`: the same reports, the same mesh from `to_mesh` and
/// `into_mesh`, and every query of `mesh_view` the same bits as on `want`.
#[allow(clippy::type_complexity)]
fn check_view(
    st: &ModifierStack,
    base: &Mesh,
    n: usize,
    want: &Mesh,
    rep: &[(Option<String>, Vec<String>, usize, usize)],
) {
    let v = st.evaluate_view_until(base, n);
    let got: Vec<_> = v
        .stages
        .iter()
        .map(|s| (s.error.clone(), s.warnings.clone(), s.faces, s.vertices))
        .collect();
    assert_eq!(got, rep, "view stage reports, first {n}");
    let m = v.to_mesh();
    assert!(m == *want, "view mesh after the first {n} stages");
    assert_eq!(mesh_content_hash(&m), mesh_content_hash(want));
    let attr_names = |m: &Mesh, d| m.attr_names(d).map(String::from).collect::<Vec<_>>();
    for d in [AttrDomain::Vertex, AttrDomain::Corner, AttrDomain::Face] {
        assert_eq!(attr_names(&m, d), attr_names(want, d), "view layer order");
    }
    if let Some(whole) = v.as_mesh() {
        assert!(whole == want, "as_mesh is the result");
        assert!(!v.shading_dropped());
    }
    let mv = v.mesh_view();
    assert_eq!(bits(mv.positions()), bits(want.positions()));
    assert_eq!((v.num_vertices(), v.num_faces()), (want.num_vertices(), want.num_faces()));
    assert_eq!(mv.num_edges(), want.num_edges());
    assert_eq!(v.bounding_box(), want.bounding_box());
    assert_eq!(bits(&mv.vertex_normals()), bits(&want.vertex_normals()), "vertex normals");
    assert_eq!(bits(&mv.face_normals()), bits(&want.face_normals()), "face normals");
    assert_eq!(mv.triangulate(), want.triangulate());
    assert_eq!(mv.to_triangles(), want.to_triangles());
    assert!(mv.to_mesh() == crate::MeshView::of(want).to_mesh() || v.shading_dropped());
    assert!(v.into_mesh() == *want, "into_mesh");
}

/// Checks `evaluate_until(n)` and `evaluate_view_until(n)` against
/// [`reference`] for every `n`, then the whole stack again from the cache
/// (same `Arc`).
fn check(st: &ModifierStack, base: &Mesh) {
    for n in 0..=st.len() {
        // The view first (from whatever the cache holds), then again after
        // `evaluate` built the result into the cache.
        let (want, rep) = reference(st, base, n);
        check_view(st, base, n, &want, &rep);
        let ev = st.evaluate_until(base, n);
        let (want, rep) = reference(st, base, n);
        let got: Vec<_> = ev
            .stages
            .iter()
            .map(|s| (s.error.clone(), s.warnings.clone(), s.faces, s.vertices))
            .collect();
        assert_eq!(got, rep, "stage reports, first {n}");
        assert!(*ev.mesh == want, "mesh after the first {n} stages");
        assert_eq!(mesh_content_hash(&ev.mesh), mesh_content_hash(&want));
        let attr_names = |m: &Mesh, d| m.attr_names(d).map(String::from).collect::<Vec<_>>();
        for d in [AttrDomain::Vertex, AttrDomain::Corner, AttrDomain::Face] {
            assert_eq!(attr_names(&ev.mesh, d), attr_names(&want, d), "layer order");
        }
        check_view(st, base, n, &want, &rep);
    }
    let a = st.evaluate(base);
    let b = st.evaluate(base);
    // (With no enabled stage `evaluate` returns a fresh copy of the base,
    // as it always has.)
    assert!(
        !st.has_enabled() || Arc::ptr_eq(&a.mesh, &b.mesh),
        "a cached result is returned as is"
    );
    assert!(b.stages.iter().all(|s| s.cached || !s.enabled));
    // From a cold cache too, through the view first and through
    // `evaluate` first.
    st.clear_cache();
    let (want, rep) = reference(st, base, st.len());
    check_view(st, base, st.len(), &want, &rep);
    assert!(*st.evaluate(base).mesh == want);
    st.clear_cache();
    assert!(*st.evaluate(base).mesh == want);
    check_view(st, base, st.len(), &want, &rep);
}

/// A sphere with dead slots (a deleted face, its vertices kept isolated or
/// removed), stored normals and tangents between other layers.
fn base() -> Mesh {
    let mut m = Mesh::uv_sphere(1.0, 24, 12);
    let f = m.faces().nth(40).unwrap();
    m.delete_face(f, true).unwrap();
    let f = m.faces().nth(7).unwrap();
    m.delete_face(f, false).unwrap();
    assert!(m.has_garbage());
    let nc = m.halfedge_slots();
    let nv = m.vertex_slots();
    m.add_attr(AttrDomain::Corner, "uv0", AttrKind::Vec2);
    m.set_attr(
        AttrDomain::Corner,
        NORMAL,
        AttrData::Vec3((0..nc).map(|i| [0.0, (i % 3) as f32, 1.0]).collect()),
    )
    .unwrap();
    m.add_attr(AttrDomain::Corner, "after", AttrKind::F32);
    m.set_attr(
        AttrDomain::Vertex,
        TANGENT,
        AttrData::Vec4((0..nv).map(|i| [1.0, 0.0, 0.0, (i % 2) as f32]).collect()),
    )
    .unwrap();
    m.add_attr(AttrDomain::Vertex, "w", AttrKind::F32);
    m.set_attr(
        AttrDomain::Vertex,
        NORMAL,
        AttrData::Vec3(vec![[0.0, 0.0, 1.0]; nv]),
    )
    .unwrap();
    m
}

fn deform(mode: SimpleDeformMode, axis: ModAxis, angle: f32) -> ModifierKind {
    ModifierKind::SimpleDeform(SimpleDeformParams {
        axis,
        angle_deg: Some(angle),
        ..SimpleDeformParams::new(mode)
    })
}

fn lattice() -> ModifierKind {
    ModifierKind::Lattice(LatticeParams {
        resolution: [3, 3, 3],
        interpolation: LatticeInterpolation::Bspline,
        points: vec![LatticePoint {
            index: [1, 2, 1],
            offset: Some([0.0, 0.4, 0.1]),
            position: None,
        }],
        ..LatticeParams::default()
    })
}

fn wave(along_normals: bool) -> ModifierKind {
    ModifierKind::Wave(WaveParams {
        height: 0.1,
        width: 0.5,
        narrowness: 1.5,
        along_normals,
        normal_axes: vec![ModAxis::X, ModAxis::Y, ModAxis::Z],
        ..WaveParams::default()
    })
}

fn smooth(factor: f32, repeat: u32) -> ModifierKind {
    ModifierKind::Smooth {
        factor,
        repeat,
        axes: None,
    }
}

fn cast(factor: f32) -> ModifierKind {
    ModifierKind::Cast {
        shape: CastShape::Cuboid,
        factor,
        radius: 0.0,
        size: 0.0,
        size_from_radius: true,
        axes: None,
        center: None,
        cylinder_axis: None,
    }
}

#[test]
fn chains_of_move_only_stages_match_whole_copies() {
    let mut st = ModifierStack::new();
    st.push(deform(SimpleDeformMode::Twist, ModAxis::Z, 90.0));
    st.push(deform(SimpleDeformMode::Bend, ModAxis::X, 45.0));
    st.push(smooth(0.5, 3));
    st.push(cast(0.3));
    st.push(lattice());
    st.push(wave(false));
    // Reads vertex normals, computed from the positions stage below it.
    st.push(wave(true));
    st.push(deform(SimpleDeformMode::Taper, ModAxis::Z, 0.0));
    st.push(ModifierKind::Subdivide { levels: 1 });
    st.push(smooth(0.25, 2));
    check(&st, &base());
}

#[test]
fn no_op_and_failing_move_stages_pass_through() {
    let mut st = ModifierStack::new();
    st.push(smooth(0.0, 3)); // warns, nothing moves, normals kept
    st.push(deform(SimpleDeformMode::Twist, ModAxis::Z, 0.0)); // warns
    st.push(deform(SimpleDeformMode::Twist, ModAxis::Z, 120.0));
    // Grows each pass: positions overflow, the stage fails and passes its
    // input through.
    st.push(smooth(10.0, 1000));
    st.push(cast(0.0)); // warns
    st.push(ModifierKind::Weld {
        distance: 1e-3,
        mode: WeldMode::All,
    });
    st.push(cast(0.5));
    let b = base();
    check(&st, &b);
    let ev = st.evaluate(&b);
    assert!(ev.stages[3].error.as_deref().unwrap().contains("NonFinitePosition"));
    // A failing first stage, then a disabled one.
    let mut st = ModifierStack::new();
    st.push(smooth(10.0, 1000));
    st.push(cast(0.5));
    st.entries_mut()[1].enabled = false;
    check(&st, &b);
}

#[test]
fn toggles_edits_and_limits_reuse_the_cache_correctly() {
    let b = base();
    let mut st = ModifierStack::new();
    st.push(deform(SimpleDeformMode::Twist, ModAxis::Z, 60.0));
    st.push(smooth(0.5, 2));
    st.push(lattice());
    check(&st, &b);
    st.entries_mut()[1].enabled = false;
    check(&st, &b);
    st.entries_mut()[1].enabled = true;
    check(&st, &b);
    st.entries_mut()[2] = cast(0.4).into_entry();
    check(&st, &b);
    // A face limit under the input's count fails every move-only stage
    // the way the whole-mesh path does.
    st.set_face_limit(Some(10));
    check(&st, &b);
    st.set_face_limit(None);
    check(&st, &b);
    // Applying the stack bakes the same mesh.
    let (want, _) = reference(&st, &b, st.len());
    let mut baked = b.clone();
    st.apply_all(&mut baked);
    assert!(baked == want);
}

#[cfg(any(
    feature = "cloth",
    feature = "weights",
    feature = "command",
    feature = "boolean",
    feature = "decimate"
))]
#[test]
fn shrinkwrap_stages_match_whole_copies() {
    let target = Arc::new(Mesh::cube(1.2));
    let wrap = |mode: WrapMethod, axis: Option<AxisArg>| ModifierKind::Shrinkwrap {
        target: "t".into(),
        mode,
        snap: SnapMode::OnSurface,
        offset: 0.01,
        axis,
        positive: Some(true),
        negative: Some(true),
        cull: None,
        invert_cull: None,
        limit: None,
    };
    for (mode, axis) in [
        (WrapMethod::Nearest, None),
        (WrapMethod::NearestVertex, None),
        (WrapMethod::Project, Some(AxisArg::Named(ModAxis::X))),
        // Along vertex normals (computed from the stage's input).
        (WrapMethod::Project, None),
    ] {
        let mut st = ModifierStack::new();
        st.push(deform(SimpleDeformMode::Twist, ModAxis::Z, 45.0));
        st.push(wrap(mode, axis));
        st.push(smooth(0.5, 1));
        st.set_operand("t", Operand::Mesh(target.clone()));
        check(&st, &base());
        // An unbound target fails the stage.
        let st2 = ModifierStack::from_entries(st.entries().to_vec());
        check(&st2, &base());
        // First (on the base itself) and after a topology stage.
        let mut st3 = ModifierStack::new();
        st3.push(wrap(mode, axis));
        st3.push(ModifierKind::Subdivide { levels: 1 });
        st3.push(wrap(mode, axis));
        st3.set_operand("t", Operand::Mesh(target.clone()));
        check(&st3, &base());
    }
}

#[test]
fn normals_reading_stages_first_and_after_topology() {
    let mut st = ModifierStack::new();
    st.push(wave(true));
    st.push(ModifierKind::Subdivide { levels: 1 });
    st.push(wave(true));
    st.push(deform(SimpleDeformMode::Bend, ModAxis::X, 30.0));
    st.push(wave(true));
    check(&st, &base());
    // An empty stack and an all-disabled one: the view is the base.
    let empty = ModifierStack::new();
    check(&empty, &base());
    let b = base();
    let v = empty.evaluate_view(&b);
    assert!(std::ptr::eq(v.topology(), &b), "no copy of the base");
    assert!(v.as_mesh().is_some());
    st.entries_mut().iter_mut().for_each(|e| e.enabled = false);
    check(&st, &b);
}

/// The view of a deformed large mesh (chunked and gather normal kernels,
/// quads and n-gons) reads the same bits as the built mesh, and the
/// exporters and preview buffers write the same bytes from either.
#[test]
fn views_export_like_meshes() {
    let mut big = Mesh::uv_sphere(1.0, 160, 80);
    // An n-gon: dissolve a few edges.
    let es: Vec<_> = big.edges().skip(500).step_by(97).take(12).collect();
    crate::ops::dissolve_edges(&mut big, &es);
    assert!(big.faces().any(|f| big.face_degree(f) > 4), "an n-gon");
    let subdivided = {
        let mut m = Mesh::uv_sphere(1.0, 40, 20);
        crate::ops::subdivide_catmull_clark(&mut m, 2);
        m
    };
    for b in [big, subdivided, base()] {
        let mut st = ModifierStack::new();
        st.push(deform(SimpleDeformMode::Twist, ModAxis::Z, 70.0));
        st.push(wave(true));
        let want = st.evaluate(&b).mesh;
        st.clear_cache();
        let v = st.evaluate_view(&b);
        assert!(v.as_mesh().is_none(), "positions over the base");
        let mv = v.mesh_view();
        assert_eq!(bits(&mv.vertex_normals()), bits(&want.vertex_normals()));
        for z_up in [false, true] {
            assert_eq!(
                crate::io::stl::export_stl_views(&[mv, crate::MeshView::of(&b)], z_up).unwrap(),
                crate::io::stl::export_stl(&[&want, &b], z_up).unwrap(),
                "stl z_up {z_up}"
            );
            let mut w = Vec::new();
            crate::io::stl::export_stl_views_to(&[mv], z_up, &mut w).unwrap();
            assert_eq!(w, crate::io::stl::export_stl(&[&want], z_up).unwrap());
        }
        #[cfg(feature = "command")]
        for flat in [false, true] {
            assert!(
                crate::command::preview_buffers_view(mv, flat)
                    == crate::command::preview_buffers(&want, flat),
                "preview flat {flat}"
            );
        }
        assert!(v.into_mesh() == *want);
    }
}

trait IntoEntry {
    fn into_entry(self) -> ModifierEntry;
}

impl IntoEntry for ModifierKind {
    fn into_entry(self) -> ModifierEntry {
        ModifierEntry::new(self)
    }
}
