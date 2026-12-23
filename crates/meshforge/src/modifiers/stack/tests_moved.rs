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

/// Checks `evaluate_until(n)` against [`reference`] for every `n`, then the
/// whole stack again from the cache (same `Arc`).
fn check(st: &ModifierStack, base: &Mesh) {
    for n in 0..=st.len() {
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
    }
    let a = st.evaluate(base);
    let b = st.evaluate(base);
    assert!(Arc::ptr_eq(&a.mesh, &b.mesh), "a cached result is returned as is");
    assert!(b.stages.iter().all(|s| s.cached || !s.enabled));
    // From a cold cache too.
    st.clear_cache();
    let (want, _) = reference(st, base, st.len());
    assert!(*st.evaluate(base).mesh == want);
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
    // Reads vertex normals: the whole-mesh path, over a positions stage.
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
        // Along vertex normals: the whole-mesh path.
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
