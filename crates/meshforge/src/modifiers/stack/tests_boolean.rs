//! The boolean modifier in a stack: operand bindings, order, errors.

use super::*;
use crate::ops::signed_volume;

fn boxed(size: f32, at: Vec3) -> Mesh {
    let mut m = Mesh::cube(size);
    for p in m.positions_mut() {
        *p = add(*p, at);
    }
    m
}

fn boolean(with: &str, mode: BooleanModifierMode) -> ModifierKind {
    ModifierKind::Boolean {
        with: with.into(),
        mode,
    }
}

fn mirror_x() -> ModifierKind {
    ModifierKind::Mirror {
        axis: ModAxis::X,
        merge_distance: 1e-4,
    }
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-5
}

#[test]
fn boolean_stage_cuts_with_the_bound_operand() {
    let base = Mesh::cube(2.0);
    let mut st = ModifierStack::new();
    st.push(boolean("c", BooleanModifierMode::Difference));
    assert_eq!(st.operand_names(), vec!["c"]);
    assert!(st.set_operand("c", Operand::Mesh(Arc::new(boxed(2.0, [1.0, 0.0, 0.0])))));
    let ev = st.evaluate(&base);
    assert_eq!(ev.stages[0].error, None, "{:?}", ev.stages[0]);
    assert!(close(signed_volume(&ev.mesh), 4.0), "{}", signed_volume(&ev.mesh));
    assert!(ev.mesh.boundary_loops().is_empty());
    ev.mesh.validate().unwrap();
    // The base is untouched (non-destructive).
    assert_eq!(base, Mesh::cube(2.0));
    for (mode, v) in [
        (BooleanModifierMode::Union, 12.0),
        (BooleanModifierMode::Intersection, 4.0),
    ] {
        st.entries_mut()[0].kind = boolean("c", mode);
        let ev = st.evaluate(&base);
        assert!(close(signed_volume(&ev.mesh), v), "{mode:?}");
    }
}

/// A box at x in [0.5, 1.5] and a cutter at x in [-0.25, 0.75]: mirroring
/// before the cut keeps the mirrored copy whole; mirroring after it
/// mirrors the cut too.
#[test]
fn stack_order_decides_what_is_cut() {
    let base = boxed(1.0, [1.0, 0.0, 0.0]);
    let cutter = Arc::new(boxed(1.0, [0.25, 0.0, 0.0]));
    let mut first = ModifierStack::new();
    first.push(mirror_x());
    first.push(boolean("c", BooleanModifierMode::Difference));
    first.set_operand("c", Operand::Mesh(cutter.clone()));
    let mut second = ModifierStack::new();
    second.push(boolean("c", BooleanModifierMode::Difference));
    second.push(mirror_x());
    second.set_operand("c", Operand::Mesh(cutter));
    let a = first.evaluate(&base).mesh;
    let b = second.evaluate(&base).mesh;
    assert!(close(signed_volume(&a), 1.75), "{}", signed_volume(&a));
    assert!(close(signed_volume(&b), 1.5), "{}", signed_volume(&b));
    for m in [&a, &b] {
        assert!(m.boundary_loops().is_empty());
        m.validate().unwrap();
    }
}

#[test]
fn a_new_operand_recomputes_from_its_stage_on() {
    let base = Mesh::cube(2.0);
    let mut st = ModifierStack::new();
    st.push(ModifierKind::Transform {
        translate: [0.0, 0.0, 0.0],
        rotate_deg: [0.0, 0.0, 0.0],
        scale: [1.0, 1.0, 1.0],
    });
    st.push(boolean("c", BooleanModifierMode::Difference));
    st.push(ModifierKind::Subdivide { levels: 1 });
    let c1 = Arc::new(boxed(2.0, [1.0, 0.0, 0.0]));
    st.set_operand("c", Operand::Mesh(c1.clone()));
    let v1 = signed_volume(&st.evaluate(&base).mesh);
    let ev = st.evaluate(&base);
    assert!(ev.stages.iter().all(|s| s.cached));
    // The same mesh again (same Arc, or equal content) is no change.
    assert!(!st.set_operand("c", Operand::Mesh(c1.clone())));
    assert!(!st.set_operand("c", Operand::Mesh(Arc::new((*c1).clone()))));
    assert_eq!(st.operand_key("c"), Some(mesh_content_hash(&c1)));
    // A moved operand: the stage before the boolean stays cached.
    assert!(st.set_operand("c", Operand::Mesh(Arc::new(boxed(2.0, [1.5, 0.0, 0.0])))));
    let ev = st.evaluate(&base);
    assert_eq!(
        ev.stages.iter().map(|s| s.cached).collect::<Vec<_>>(),
        vec![true, false, false]
    );
    assert!(signed_volume(&ev.mesh) > v1 + 0.1);
    // apply_entry reads the binding as well.
    let mut cage = base.clone();
    let mut st2 = st.clone();
    st2.apply_entry(&mut cage, 1).unwrap();
    assert!(close(signed_volume(&cage), 6.0), "{}", signed_volume(&cage));
    assert_eq!(st2.len(), 2);
}

#[test]
fn an_unbound_or_unavailable_operand_passes_the_input_through() {
    let base = Mesh::cube(2.0);
    let mut st = ModifierStack::new();
    st.push(boolean("c", BooleanModifierMode::Difference));
    st.push(ModifierKind::Subdivide { levels: 1 });
    let ev = st.evaluate(&base);
    let e = ev.stages[0].error.as_deref().unwrap();
    assert!(e.starts_with("with: ") && e.contains("'c'"), "{e}");
    // The rest of the stack still runs on the input.
    assert_eq!(ev.stages[1].error, None);
    assert_eq!(ev.mesh.num_faces(), 24);
    assert!(st.set_operand("c", Operand::Unavailable("operand 'c' does not exist".into())));
    let ev = st.evaluate(&base);
    assert_eq!(
        ev.stages[0].error.as_deref(),
        Some("with: operand 'c' does not exist")
    );
    // Removing the entry drops the binding on retain.
    st.entries_mut().remove(0);
    st.retain_operands();
    assert_eq!(st.operand_key("c"), None);
}

#[test]
fn open_meshes_are_refused_by_the_stage() {
    let mut st = ModifierStack::new();
    st.push(boolean("c", BooleanModifierMode::Union));
    st.set_operand("c", Operand::Mesh(Arc::new(Mesh::grid(2, 2, 1.0, 1.0))));
    let ev = st.evaluate(&Mesh::cube(2.0));
    let e = ev.stages[0].error.as_deref().unwrap();
    assert!(e.starts_with("with: operand 'c' is open"), "{e}");
    assert_eq!(*ev.mesh, Mesh::cube(2.0));
    st.set_operand("c", Operand::Mesh(Arc::new(Mesh::cube(1.0))));
    let ev = st.evaluate(&Mesh::grid(2, 2, 1.0, 1.0));
    let e = ev.stages[0].error.as_deref().unwrap();
    assert!(e.starts_with("the stage's input is open"), "{e}");
}

#[test]
fn an_empty_operand_or_input() {
    let base = Mesh::cube(2.0);
    let mut st = ModifierStack::new();
    st.push(boolean("c", BooleanModifierMode::Difference));
    st.set_operand("c", Operand::Mesh(Arc::new(Mesh::new())));
    for (mode, faces) in [
        (BooleanModifierMode::Union, 6),
        (BooleanModifierMode::Difference, 6),
        (BooleanModifierMode::Intersection, 0),
    ] {
        st.entries_mut()[0].kind = boolean("c", mode);
        let ev = st.evaluate(&base);
        assert_eq!(ev.stages[0].error, None);
        assert!(ev.stages[0].warnings[0].contains("has no faces"));
        assert_eq!(ev.mesh.num_faces(), faces, "{mode:?}");
    }
    st.set_operand("c", Operand::Mesh(Arc::new(Mesh::cube(1.0))));
    for (mode, faces) in [
        (BooleanModifierMode::Union, 6),
        (BooleanModifierMode::Difference, 0),
    ] {
        st.entries_mut()[0].kind = boolean("c", mode);
        let ev = st.evaluate(&Mesh::new());
        assert!(ev.stages[0].warnings[0].contains("input has no faces"));
        assert_eq!(ev.mesh.num_faces(), faces, "{mode:?}");
    }
}

#[test]
fn apply_outside_a_stack_and_validation() {
    let k = boolean("c", BooleanModifierMode::Difference);
    let mut m = Mesh::cube(1.0);
    let e = k.apply(&mut m).unwrap_err();
    assert!(e.contains("set_operand"), "{e}");
    assert_eq!(k.type_name(), "boolean");
    assert_eq!(
        boolean(" ", BooleanModifierMode::Union).validate().unwrap_err().field,
        "with"
    );
    // Parameters are part of the cache key.
    assert_ne!(
        k.cache_key(),
        boolean("d", BooleanModifierMode::Difference).cache_key()
    );
    assert_ne!(
        k.cache_key(),
        boolean("c", BooleanModifierMode::Union).cache_key()
    );
}

#[cfg(feature = "command")]
#[test]
fn boolean_json_roundtrip() {
    let e: ModifierEntry = serde_json::from_str(
        r#"{"type":"boolean","with":"cutter","mode":"difference","enabled":false}"#,
    )
    .unwrap();
    assert_eq!(e.kind, boolean("cutter", BooleanModifierMode::Difference));
    assert!(!e.enabled);
    let s = serde_json::to_string(&e).unwrap();
    let back: ModifierEntry = serde_json::from_str(&s).unwrap();
    assert_eq!(back, e);
    assert!(serde_json::from_str::<ModifierEntry>(
        r#"{"type":"boolean","with":"c","mode":"subtract"}"#
    )
    .is_err());
    assert!(serde_json::from_str::<ModifierEntry>(r#"{"type":"boolean","mode":"union"}"#).is_err());
}

/// The hard limit: a boolean stage whose result could pass it, and an
/// array after it, fail and pass their input through; the limit is part
/// of the cache key, so raising it recomputes.
#[test]
fn the_face_limit_stops_boolean_and_later_stages() {
    let base = Mesh::cube(2.0);
    let cutter = Mesh::cylinder(0.5, 4.0, 256, true);
    let mut st = ModifierStack::new();
    st.push(boolean("c", BooleanModifierMode::Difference));
    st.set_operand("c", Operand::Mesh(Arc::new(cutter)));
    let free = st.evaluate(&base);
    assert_eq!(free.stages[0].error, None);
    let real = free.mesh.num_faces();
    assert!(real > 256, "{real}");
    // One below the result: refused on the real output.
    assert!(st.set_face_limit(Some(real - 1)));
    let ev = st.evaluate(&base);
    let e = ev.stages[0].error.as_deref().unwrap();
    assert!(e.starts_with(&format!("the stage would make about {real} faces")), "{e}");
    assert_eq!(ev.mesh.num_faces(), 6);
    // Exactly the result fits; changing the limit recomputes (it is in
    // the cache key).
    st.set_face_limit(Some(real));
    let ev = st.evaluate(&base);
    assert_eq!(ev.stages[0].error, None);
    assert!(!ev.stages[0].cached);
    assert_eq!(ev.mesh.num_faces(), real);
    // A small boolean is under the work cap's floor whatever the limit:
    // a tiny limit refuses it on its output.
    st.set_face_limit(Some(8));
    let e = st.evaluate(&base).stages[0].error.clone().unwrap();
    assert!(e.starts_with("the stage would make about"), "{e}");
    // A big cutter's work bound (its triangles plus 12 per crossing, over
    // 65,536 here) is past the cap: the boolean stops before it builds
    // anything.
    let mut big = ModifierStack::new();
    big.push(boolean("c", BooleanModifierMode::Difference));
    big.set_operand("c", Operand::Mesh(Arc::new(Mesh::cylinder(0.5, 4.0, 8192, true))));
    big.set_face_limit(Some(8));
    let e = big.evaluate(&base).stages[0].error.clone().unwrap();
    assert!(e.starts_with("the boolean's work bound"), "{e}");
    assert!(crate::modifiers::is_limit_refusal(&e));
    st.set_face_limit(Some(real));
    // An array after the boolean is checked on its real input.
    st.push(ModifierKind::Array {
        count: 200,
        offset: Some([3.0, 0.0, 0.0]),
        axis: None,
        angle_deg: None,
        center: None,
        merge_distance: 0.0,
        count2: None,
        offset2: None,
        count3: None,
        offset3: None,
        rotate_copies: None,
    });
    let ev = st.evaluate(&base);
    assert_eq!(ev.stages[0].error, None);
    let e = ev.stages[1].error.as_deref().unwrap();
    assert!(e.contains(&format!("{} faces", 200 * real)), "{e}");
    assert_eq!(ev.mesh.num_faces(), real);
    // No limit: the array runs.
    st.set_face_limit(None);
    assert_eq!(st.evaluate(&base).mesh.num_faces(), 200 * real);
}
