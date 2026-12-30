//! `remesh`, `skin_mesh` and the remesh, decimate and skin modifiers.

use super::Session;
use serde_json::{json, Value};

fn run(s: &mut Session, c: Value) -> Value {
    serde_json::from_str(&s.apply_json(&c.to_string())).unwrap()
}

fn ok(s: &mut Session, c: Value) -> Value {
    let r = run(s, c);
    assert_eq!(r["ok"], true, "{r}");
    r["result"].clone()
}

fn fails(s: &mut Session, c: Value, field: &str, has: &str) {
    let r = run(s, c);
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["error"]["field"], field, "{r}");
    assert!(r["error"].to_string().contains(has), "{r}");
}

fn faces(s: &Session, n: &str) -> usize {
    s.object(n).unwrap().mesh.num_faces()
}

#[test]
fn voxel_remesh_and_undo() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c","size":1}),
    );
    let r = ok(
        &mut s,
        json!({"op":"remesh","object":"c","voxel_size":0.1,"reply":"full"}),
    );
    assert!(
        r["warnings"].to_string().contains("uv_unwrap") || r["warnings"].is_null(),
        "{r}"
    );
    assert_eq!(faces(&s, "c"), 726);
    assert!(s.object("c").unwrap().mesh.boundary_loops().is_empty());
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(faces(&s, "c"), 6);
    ok(&mut s, json!({"op":"redo"}));
    assert_eq!(faces(&s, "c"), 726);
}

#[test]
fn voxel_remesh_refusals() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c","size":1}),
    );
    let c = |v: f32| json!({"op":"remesh","object":"c","voxel_size":v});
    fails(&mut s, c(0.0), "voxel_size", "> 0");
    fails(&mut s, c(-1.0), "voxel_size", "> 0");
    // 6e6 faces are over the default 200,000.
    fails(&mut s, c(0.001), "voxel_size", "budget_exceeded");
    ok(
        &mut s,
        json!({"op":"set_limits","max_faces":16_000_000,"max_total_faces":60_000_000}),
    );
    fails(&mut s, c(0.0007), "voxel_size", "MiB");
    fails(
        &mut s,
        json!({"op":"remesh","object":"c","voxel_size":0.1,"adaptivity":2}),
        "adaptivity",
        "0..=1",
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":2,"ny":2}),
    );
    fails(
        &mut s,
        json!({"op":"remesh","object":"g","voxel_size":0.1}),
        "voxel_size",
        "solidify",
    );
    assert_eq!(faces(&s, "c"), 6);
}

/// Shape keys are vertex layers, so they follow the new surface: a key that
/// stretches the cube threefold along y still does. Projected vertices take
/// the values of the point they lie on; the others those of a triangle that
/// crosses their voxel, less than a voxel away.
#[test]
fn shape_keys_survive_a_remesh() {
    for (project, tolerance) in [(true, 1e-3), (false, 0.2)] {
        let mut s = Session::new();
        for c in [
            json!({"op":"create_primitive","kind":"cube","name":"c","size":1}),
            json!({"op":"create_primitive","kind":"cube","name":"tall","size":1}),
            json!({"op":"transform","object":"tall","target":"object","scale":[1,3,1]}),
            json!({"op":"shape_key_add","object":"c","name":"up","from_object":"tall","value":0}),
            json!({"op":"remesh","object":"c","voxel_size":0.2,"project":project}),
        ] {
            ok(&mut s, c);
        }
        let o = s.object("c").unwrap();
        let before = o.mesh.positions().to_vec();
        let d = crate::shape_keys::offsets(&o.mesh, "up").unwrap().to_vec();
        assert_eq!(d.len(), before.len());
        assert!(o.mesh.num_faces() > 100);
        for (p, d) in before.iter().zip(&d) {
            let off = [d[0], d[1] - 2.0 * p[1], d[2]];
            assert!(
                off.iter().all(|x| x.abs() < tolerance),
                "project {project}, {p:?}: {d:?}"
            );
        }
        ok(
            &mut s,
            json!({"op":"shape_key_set","object":"c","name":"up","value":1}),
        );
        ok(&mut s, json!({"op":"shape_key_apply","object":"c"}));
        let after = s.object("c").unwrap().mesh.positions();
        for ((q, p), d) in after.iter().zip(&before).zip(&d) {
            for a in 0..3 {
                assert!((q[a] - p[a] - d[a]).abs() < 1e-5, "{p:?} {d:?} {q:?}");
            }
        }
    }
}

#[test]
fn skin_mesh_with_a_skeleton() {
    let mut s = Session::new();
    let c = json!({"op":"skin_mesh","name":"critter","points":[[0,0,0],[0,1,0],[0.6,1.6,0],[-0.6,1.6,0]],
        "edges":[[0,1],[1,2],[1,3]],"radius":0.15,"skeleton":"bones"});
    let r = ok(&mut s, c.clone());
    assert_eq!(r["created_objects"], json!(["critter"]), "{r}");
    let o = s.object("critter").unwrap();
    assert!(o.mesh.skin_weights().is_some());
    assert!(o.mesh.boundary_loops().is_empty());
    ok(
        &mut s,
        json!({"op":"pose","object":"critter","rotations":{"point_1":[0,0,30]}}),
    );
    let r = run(&mut s, c.clone());
    assert_eq!(r["error"]["code"], "object_exists", "{r}");
    let mut d = c.clone();
    d["name"] = json!("other");
    fails(&mut s, d, "skeleton", "bones");
    ok(&mut s, json!({"op":"undo","steps":2}));
    ok(&mut s, c);
    fails(
        &mut s,
        json!({"op":"skin_mesh","points":[[0,0,0],[1,0,0]],"edges":[[0,2]]}),
        "edges",
        "does not exist",
    );
}

#[cfg(feature = "decimate")]
#[test]
fn live_stages() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"b","radius":1,"segments":32,"rings":16}),
    );
    let base = faces(&s, "b");
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"b","modifiers":[
            {"type":"remesh","voxel_size":0.1},
            {"type":"decimate","ratio":0.25}
        ]}),
    );
    let info = s.object("b").unwrap().modifiers_info();
    assert!(
        info.stages.iter().all(|x| x.error.is_none()),
        "{:?}",
        info.stages
    );
    let (a, z) = (info.stages[0].faces, info.stages[1].faces);
    assert!(a > 1000 && z <= a / 2 + 1 && z > a / 3, "{a} {z}");
    // The cage is untouched and still editable.
    assert_eq!(faces(&s, "b"), base);
    ok(
        &mut s,
        json!({"op":"transform","object":"b","target":"object","scale":2}),
    );
    let info = s.object("b").unwrap().modifiers_info();
    assert!(info.stages[0].faces > 3 * a);
    ok(
        &mut s,
        json!({"op":"apply_modifier","object":"b","index":0}),
    );
    assert!(faces(&s, "b") > 3 * a);
}

#[test]
fn live_stage_refusals() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c","size":1}),
    );
    let add = |m: Value| json!({"op":"add_modifier","object":"c","modifier":m});
    for (m, field, has) in [
        (
            json!({"type":"remesh","voxel_size":0}),
            "modifier.voxel_size",
            "> 0",
        ),
        (
            json!({"type":"remesh","voxel_size":0.1,"adaptivity":-1}),
            "modifier.adaptivity",
            "0..=1",
        ),
        (json!({"type":"decimate"}), "modifier.ratio", "exactly one"),
        (
            json!({"type":"decimate","ratio":0.5,"triangles":4}),
            "modifier.ratio",
            "exactly one",
        ),
        (
            json!({"type":"decimate","ratio":1.5}),
            "modifier.ratio",
            "(0, 1]",
        ),
        (
            json!({"type":"skin","points":[]}),
            "modifier.points",
            "points",
        ),
    ] {
        fails(&mut s, add(m), field, has);
    }
    // Too many faces: refused, or an error on the stage once it is live.
    let r = run(&mut s, add(json!({"type":"remesh","voxel_size":0.001})));
    assert_eq!(r["error"]["code"], "budget_exceeded", "{r}");
}

#[test]
fn skin_stage_joins_the_input() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c","size":0.2,"center":[5,0,0]}),
    );
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"c","modifiers":[
            {"type":"skin","points":[[0,0,0],[0,1,0],[1,2,0]],"radius":0.1,"even":false},
            {"type":"subdivide","levels":1}
        ]}),
    );
    let info = s.object("c").unwrap().modifiers_info();
    assert!(
        info.stages.iter().all(|x| x.error.is_none()),
        "{:?}",
        info.stages
    );
    assert_eq!(info.stages[0].faces, 6 + 10);
}

/// Linked copies: a remesh of the source, and one through a copy with
/// `on_edit` all, change the shared mesh; the copy stays in its place.
#[test]
fn linked_copies_follow_a_remesh() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"a","size":1}),
    );
    ok(
        &mut s,
        json!({"op":"duplicate","object":"a","name":"b","linked":true,"translate":[3,0,0]}),
    );
    let at = |s: &Session, n: &str| {
        let m = s.object(n).unwrap().evaluated();
        let b = m.bounding_box().unwrap();
        (m.num_faces(), 0.5 * (b.min[0] + b.max[0]))
    };
    ok(
        &mut s,
        json!({"op":"remesh","object":"a","voxel_size":0.25}),
    );
    assert_eq!(at(&s, "a").0, at(&s, "b").0);
    assert!((at(&s, "b").1 - 3.0).abs() < 1e-5);
    ok(
        &mut s,
        json!({"op":"set_linked_edit","object":"b","on_edit":"all"}),
    );
    ok(&mut s, json!({"op":"remesh","object":"b","voxel_size":0.1}));
    // 6 x 11 x 11 on a sharp cube; the first remesh took a sliver off its
    // corners, so three faces go at each.
    assert_eq!(at(&s, "a").0, 702);
    assert_eq!(at(&s, "b").0, 702);
    assert!(at(&s, "a").1.abs() < 1e-5 && (at(&s, "b").1 - 3.0).abs() < 1e-5);
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(at(&s, "a").0, at(&s, "b").0);
    assert!(at(&s, "a").0 < 200, "{}", at(&s, "a").0);
}

/// Objects without faces are refused by name, and stay as they were.
#[test]
fn curves_hair_and_empties_are_refused() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"ico_sphere","name":"ball","subdivisions":2}),
    );
    ok(
        &mut s,
        json!({"op":"curve_create","name":"path","splines":[{"points":[[0,0,0],[1,0,0]]}]}),
    );
    ok(
        &mut s,
        json!({"op":"hair_generate","object":"ball","name":"fur","count":20,"length":0.1}),
    );
    ok(&mut s, json!({"op":"add_empty","name":"spot"}));
    for (n, has) in [
        ("path", "curve_to_mesh"),
        ("fur", "hair"),
        ("spot", "empty"),
    ] {
        let r = run(&mut s, json!({"op":"remesh","object":n,"voxel_size":0.1}));
        assert_eq!(r["ok"], false, "{r}");
        assert!(r["error"].to_string().contains(has), "{r}");
        for m in [
            json!({"type":"remesh","voxel_size":0.1}),
            json!({"type":"decimate","ratio":0.5}),
            json!({"type":"skin","points":[[0,0,0],[1,0,0]]}),
        ] {
            let r = run(&mut s, json!({"op":"add_modifier","object":n,"modifier":m}));
            assert_eq!(r["ok"], false, "{n}: {r}");
        }
    }
    // The surface under hair can be remeshed: the strands stay.
    ok(
        &mut s,
        json!({"op":"remesh","object":"ball","voxel_size":0.1}),
    );
    assert!(s.object("fur").unwrap().hair.is_some());
}

/// A skin with a skeleton under rig constraints: remeshing keeps the
/// weights, so the constrained pose moves the new surface too.
#[test]
fn a_constrained_skin_can_be_remeshed() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"skin_mesh","name":"arm","points":[[0,0,0],[1,0.1,0],[2,0,0],[2.4,0,0]],
        "radius":0.15,"skeleton":"rig"}),
    );
    ok(
        &mut s,
        json!({"op":"constraint_add","object":"arm","joint":"point_2",
        "constraint":{"type":"ik","target":[1,1.2,0]}}),
    );
    let reach = |s: &mut Session| {
        let r = ok(
            s,
            json!({"op":"query","object":"arm","include":["counts","bbox"]}),
        );
        r.to_string()
    };
    let before = reach(&mut s);
    ok(
        &mut s,
        json!({"op":"remesh","object":"arm","voxel_size":0.06}),
    );
    let o = s.object("arm").unwrap();
    let w = o.mesh.skin_weights().unwrap();
    for v in o.mesh.vertices() {
        let t: f32 = w.get(v.index()).iter().map(|i| i.weight).sum();
        assert!((t - 1.0).abs() < 1e-4, "{t}");
    }
    assert_eq!(o.skeleton.as_deref(), Some("rig"));
    assert_ne!(reach(&mut s), before);
    let r = run(&mut s, json!({"op":"export_glb","reply":"full"}));
    assert_eq!(r["ok"], true, "{r}");
}

/// Sharp edges and UVs belong to the old edges and go; a vertex group is
/// carried over.
#[cfg(feature = "uv")]
#[test]
fn edge_marks_and_vertex_groups() {
    let mut s = Session::new();
    for c in [
        json!({"op":"create_primitive","kind":"cube","name":"c","size":1}),
        json!({"op":"shade_smooth","object":"c"}),
        json!({"op":"mark_sharp","object":"c","select":{"sharper_than_deg":30}}),
        json!({"op":"vertex_group_add","object":"c","group":"soft"}),
        json!({"op":"vertex_group_assign","object":"c","group":"soft","weight":0.8,
            "select":{"in_box":{"min":[-1,0.4,-1],"max":[1,1,1]},"domain":"vertices"}}),
        json!({"op":"uv_unwrap","object":"c"}),
    ] {
        ok(&mut s, c);
    }
    assert_eq!(s.object("c").unwrap().mesh.num_sharp(), 12);
    let r = ok(&mut s, json!({"op":"remesh","object":"c","voxel_size":0.2}));
    assert!(r["warnings"].to_string().contains("uv_unwrap"), "{r}");
    let m = &s.object("c").unwrap().mesh;
    m.validate().unwrap();
    assert!(m.attr(crate::AttrDomain::Corner, "uv0").is_none());
    assert_eq!(m.num_sharp(), 0);
    let Some(crate::AttrData::F32(w)) = m.attr(crate::AttrDomain::Vertex, "soft") else {
        panic!("the group is gone");
    };
    assert_eq!(w.len(), m.vertex_slots());
    let (mut top, mut bottom) = (0, 0);
    for (p, &w) in m.positions().iter().zip(w) {
        assert!((-1e-6..=0.8 + 1e-6).contains(&w), "{p:?}: {w}");
        if p[1] > 0.499 {
            top += 1;
            assert!((w - 0.8).abs() < 0.02, "{p:?}: {w}");
        } else if p[1] < -0.499 {
            bottom += 1;
            assert!(w < 0.02, "{p:?}: {w}");
        }
    }
    assert!(top > 9 && bottom > 9, "{top} {bottom}");
}

/// A live remesh follows the object's size: scaling it up cannot take the
/// stage past the face limit, nor can triangles made from a remesh's quads.
#[test]
fn live_stages_keep_to_the_face_limit() {
    let mut s = Session::new();
    s.set_max_faces(3000);
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c","size":1}),
    );
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"c","modifiers":[{"type":"remesh","voxel_size":0.1}]}),
    );
    assert_eq!(s.object("c").unwrap().evaluated().num_faces(), 726);
    let r = run(
        &mut s,
        json!({"op":"transform","object":"c","target":"object","scale":[100,100,100]}),
    );
    assert!(
        s.object("c").unwrap().evaluated().num_faces() <= 3000,
        "{r}"
    );
    let mut s = Session::new();
    s.set_max_faces(3000);
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c","size":1}),
    );
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"c","modifiers":[{"type":"decimate","ratio":1}]}),
    );
    run(
        &mut s,
        json!({"op":"remesh","object":"c","voxel_size":0.053}),
    );
    assert!(s.object("c").unwrap().evaluated().num_faces() <= 3000);
}

/// Faces the session really holds: shared meshes once, stacks evaluated.
fn held(s: &Session) -> u64 {
    let mut seen = Vec::new();
    let mut n = 0;
    for o in s.objects() {
        if let Some((m, _)) = o.shared() {
            let p = std::sync::Arc::as_ptr(m);
            if !seen.contains(&p) {
                seen.push(p);
                n += m.mesh.num_faces();
            }
        } else {
            n += o.evaluated().num_faces();
        }
    }
    n as u64
}

/// The session total counts what a stage before a live remesh, skin or
/// decimate adds: scenes of such objects stop at `max_total_faces`.
#[test]
fn live_stages_count_in_the_session_total() {
    let bar = json!({"type":"skin","points":[[0,0,0],[1,0,0]],"radius":0.3});
    let fine = json!({"type":"remesh","voxel_size":0.06});
    let tris = json!({"type":"decimate","ratio":1});
    let mut stacks = vec![
        ("skin", json!([bar, fine])),
        (
            "array",
            json!([{"type":"array","count":20,"offset":[0.3,0,0]}, fine]),
        ),
        ("mirror", json!([{"type":"mirror","axis":"x"}, fine])),
        (
            "solidify",
            json!([{"type":"solidify","thickness":0.4,"offset":1}, fine]),
        ),
        ("subdivide", json!([{"type":"subdivide","levels":2}, fine])),
        (
            "curve_deform",
            json!([{"type":"curve_deform","curve":"path","stretch":true,"bounds":true}, fine]),
        ),
        ("skin alone", json!([bar, {"type":"subdivide","levels":3}])),
    ];
    if cfg!(feature = "decimate") {
        stacks.push(("remesh, triangles", json!([fine, tris])));
        stacks.push(("skin, triangles", json!([bar, tris])));
    }
    for (name, stack) in stacks {
        let mut s = Session::new();
        s.set_max_faces(5000);
        s.set_max_total_faces(8000);
        ok(
            &mut s,
            json!({"op":"curve_create","name":"path","splines":[{"points":[[0,0,0],[3,0,0]]}]}),
        );
        let mut refused = None;
        for i in 0..2000 {
            let n = format!("o{i}");
            ok(
                &mut s,
                json!({"op":"create_primitive","kind":"cube","name":n,"size":0.2,"center":[1,0,0]}),
            );
            let r = run(
                &mut s,
                json!({"op":"set_modifiers","object":n,"modifiers":stack}),
            );
            assert_eq!(s.total_faces(), held(&s), "{name}");
            assert!(held(&s) <= 8000, "{name}: {} faces", held(&s));
            if r["ok"] == false {
                assert_eq!(r["error"]["code"], "budget_exceeded", "{name}: {r}");
                assert_eq!(r["error"]["limit_kind"], "total", "{name}: {r}");
                // Rolled back.
                assert!(s.object(&n).unwrap().modifiers.is_empty(), "{name}");
                refused = Some(i);
                break;
            }
        }
        let i = refused.unwrap_or_else(|| panic!("{name}: never refused"));
        assert!(i > 1, "{name}: refused at once");
    }
}

/// Everything a refused command must leave as it was.
#[allow(clippy::type_complexity)]
fn state(
    s: &Session,
) -> (
    Vec<(String, crate::Mesh, crate::Mesh, Value)>,
    Value,
    [usize; 5],
) {
    let objects = s
        .objects
        .iter()
        .map(|o| {
            let m = serde_json::to_value(o.modifiers.entries()).unwrap();
            (o.name.clone(), o.mesh.clone(), (*o.evaluated()).clone(), m)
        })
        .collect();
    let rest = json!([
        s.max_faces(),
        s.max_total_faces(),
        format!("{:?}", s.opts.default_reply),
        s.history(),
        s.total_faces()
    ]);
    let n = [
        s.undo.len(),
        s.redo.len(),
        s.images.len(),
        s.materials.len(),
        s.checkpoints.len(),
    ];
    (objects, rest, n)
}

/// `c` goes over the session total, and leaves everything as it was, the
/// evaluated meshes too.
fn refused(s: &mut Session, c: Value) {
    refused_by(s, c, "total");
}

/// `c` as a Rust caller sends it. `apply_json` holds every object while it
/// runs, so each edit works on a copy and taking it back is putting the
/// object itself back; here the object itself was changed.
fn refused_directly(s: &mut Session, c: &Value) -> String {
    let c = super::Command::from_json(c).unwrap();
    format!("{:?}", s.apply(c).unwrap_err())
}

fn refused_by(s: &mut Session, c: Value, kind: &str) {
    let was = state(s);
    let e = refused_directly(s, &c);
    assert!(
        e.contains(&format!("limit_kind: Some(\"{kind}\")")),
        "{c}: {e}"
    );
    assert!(
        state(s) == was,
        "{c} left something behind, applied directly"
    );
    let r = run(s, c.clone());
    assert_eq!(r["error"]["code"], "budget_exceeded", "{c}: {r}");
    assert_eq!(r["error"]["limit_kind"], kind, "{c}: {r}");
    assert!(state(s) == was, "{c} left something behind");
    assert_eq!(s.total_faces(), held(s), "{c}");
}

/// A host that reads the curve `p` and then the live object `l`. A command
/// that changes both stops at `l`, when the host has `p` already.
fn host_of_two(live: Value) -> Session {
    let mut s = Session::new();
    for c in [
        json!({"op":"curve_create","name":"p","splines":[{"points":[[0,0,0],[0.4,0.1,0]]}]}),
        json!({"op":"curve_create","name":"q","splines":[{"points":[[0,0,0],[2,0,0]]}]}),
        json!({"op":"create_primitive","kind":"cube","name":"l","size":0.2}),
        json!({"op":"set_modifiers","object":"l","modifiers":live}),
        json!({"op":"create_primitive","kind":"uv_sphere","name":"h","radius":0.1}),
        json!({"op":"set_modifiers","object":"h","modifiers":[
            {"type":"curve_deform","curve":"p","stretch":true,"bounds":true},
            {"type":"shrinkwrap","target":"l"}]}),
    ] {
        ok(&mut s, c);
    }
    s
}

fn path(to: [f32; 3]) -> Value {
    json!({"op":"curve_edit","object":"p","splines":[{"points":[[0,0,0],to]}]})
}

fn total_limit(s: &mut Session, n: u64) {
    ok(s, json!({"op":"set_limits","max_total_faces":n}));
}

#[test]
fn operands_are_put_back_after_a_refused_curve_edit() {
    let mut s = host_of_two(json!([
        {"type":"curve_deform","curve":"p","stretch":true,"bounds":true},
        {"type":"remesh","voxel_size":0.05}]));
    let n = s.total_faces();
    total_limit(&mut s, n + 500);
    refused(&mut s, path([3.0, 1.0, 0.0]));
}

/// `p` and `l` change, and a step back changes both again.
fn two_edits(s: &mut Session, to: [f32; 3], scale: f32) {
    ok(s, path(to));
    ok(
        s,
        json!({"op":"transform","object":"l","target":"object","scale":scale}),
    );
}

#[test]
fn operands_are_put_back_after_a_refused_restore() {
    let mut s = host_of_two(json!([{"type":"remesh","voxel_size":0.02}]));
    ok(&mut s, json!({"op":"checkpoint","name":"cp"}));
    two_edits(&mut s, [1.0, 1.0, 0.0], 0.3);
    let n = s.total_faces();
    total_limit(&mut s, n + 100);
    refused(&mut s, json!({"op":"restore","name":"cp"}));
}

/// `l` follows the curve `q`. Undo puts whole curves back, with the state
/// they had, so nothing but its own stamp tells the host to bind again.
fn host_on_two_curves(q: f32) -> Session {
    let mut s = host_of_two(json!([
        {"type":"curve_deform","curve":"q","stretch":true,"bounds":true},
        {"type":"remesh","voxel_size":0.05}]));
    ok(&mut s, path([1.0, 1.0, 0.0]));
    ok(
        &mut s,
        json!({"op":"curve_edit","object":"q","splines":[{"points":[[0,0,0],[q,0,0]]}]}),
    );
    s
}

#[test]
fn operands_are_put_back_after_a_refused_undo() {
    let mut s = host_on_two_curves(0.3);
    let n = s.total_faces();
    total_limit(&mut s, n + 100);
    refused(&mut s, json!({"op":"undo","steps":2}));
}

#[test]
fn operands_are_put_back_after_a_refused_redo() {
    let mut s = host_on_two_curves(5.0);
    ok(&mut s, json!({"op":"undo","steps":2}));
    let n = s.total_faces();
    total_limit(&mut s, n + 100);
    refused(&mut s, json!({"op":"redo","steps":2}));
}

/// Two bars whose remesh is over `max_faces` and skipped: raising it is
/// refused at the second, when the host has the first already.
#[test]
fn operands_are_put_back_after_refused_limits() {
    let mut s = Session::new();
    s.set_max_faces(2800);
    s.set_max_total_faces(6000);
    for (n, to) in [("a", [0, 1, 0]), ("b", [1, 0, 0])] {
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"cube","name":n,"size":0.01}),
        );
        ok(
            &mut s,
            json!({"op":"set_modifiers","object":n,"modifiers":[
                {"type":"skin","points":[[0,0,0],to],"radius":0.5},
                {"type":"remesh","voxel_size":0.04}]}),
        );
    }
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"h","radius":0.2}),
    );
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"h","modifiers":[
            {"type":"shrinkwrap","target":"a","mode":"nearest_vertex"},
            {"type":"shrinkwrap","target":"b"}]}),
    );
    refused(&mut s, json!({"op":"set_limits","max_faces":16000000}));
}

/// Limits go back whatever refuses them: here a stage that the higher
/// `max_faces` lets run puts copies out of the coordinate range.
#[test]
fn limits_go_back_when_the_coordinates_are_refused() {
    let mut s = Session::new();
    s.set_max_faces(2800);
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"a","size":0.01}),
    );
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"a","modifiers":[
            {"type":"skin","points":[[0,0,0],[1,0,0]],"radius":0.5},
            {"type":"remesh","voxel_size":0.05},
            {"type":"array","count":3,"offset":[6e8,0,0]}]}),
    );
    let was = state(&s);
    let r = run(
        &mut s,
        json!({"op":"set_limits","max_faces":16000000,"default_reply":"brief"}),
    );
    assert_eq!(r["error"]["field"], "result", "{r}");
    assert!(state(&s) == was);
}

/// `apply_modifier` of a middle entry replies with the live stages left on
/// the object; refused, it changes nothing.
#[test]
fn applying_a_middle_entry_counts_the_live_stages_left() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"a","size":0.2}),
    );
    // The remesh sees a cube four times as large once the scale is baked.
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"a","modifiers":[
            {"type":"remesh","voxel_size":0.05},
            {"type":"transform","scale":[4,4,4]},
            {"type":"transform","scale":[0.25,0.25,0.25]}]}),
    );
    let apply = json!({"op":"apply_modifier","object":"a","index":1});
    total_limit(&mut s, 1000);
    refused(&mut s, apply.clone());
    total_limit(&mut s, 100_000);
    let r = ok(&mut s, apply);
    assert_eq!(s.object("a").unwrap().modifiers.len(), 2);
    assert_eq!(r["modifiers"]["evaluated"]["faces"], held(&s), "{r}");
    assert!(held(&s) > 1000);
}

/// A sphere of 512 faces whose first stage keeps the rest of `stack` small.
#[cfg(feature = "decimate")]
fn held_back(name: &str, rest: &[Value]) -> Session {
    let mut s = Session::new();
    s.set_max_faces(5000);
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"t","size":3}),
    );
    add_held_back(&mut s, name, rest);
    s
}

#[cfg(feature = "decimate")]
fn add_held_back(s: &mut Session, name: &str, rest: &[Value]) {
    let mut stack = vec![json!({"type":"decimate","ratio":0.01})];
    stack.extend_from_slice(rest);
    ok(
        s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":name,"segments":32,"rings":16}),
    );
    ok(
        s,
        json!({"op":"set_modifiers","object":name,"modifiers":stack}),
    );
}

fn copies(n: u32) -> Value {
    json!({"type":"array","count":n,"offset":[2,0,0]})
}

/// Without its last live stage nothing would limit the rest of the stack.
#[cfg(feature = "decimate")]
#[test]
fn what_a_live_stage_held_back_is_checked_on_remove() {
    let remove = json!({"op":"remove_modifier","object":"a","index":0});
    refused_by(&mut held_back("a", &[copies(90)]), remove.clone(), "object");
    // A host keeps its limit, but the reply would show a skipped stage.
    let wrap = json!({"type":"shrinkwrap","target":"t"});
    refused_by(
        &mut held_back("a", &[wrap, copies(90)]),
        remove.clone(),
        "object",
    );
    // What fits may go, and the limit with it.
    let mut s = held_back("a", &[copies(3)]);
    ok(&mut s, remove);
    assert_eq!(s.object("a").unwrap().modifiers.face_limit(), None);
    assert_eq!(s.total_faces(), held(&s));
}

/// Applying the stages one by one makes the base large: the array is
/// measured on what it will really copy.
#[test]
fn what_a_live_stage_held_back_is_checked_on_apply() {
    let mut s = Session::new();
    s.set_max_faces(5000);
    let apply = json!({"op":"apply_modifier","object":"a","index":0});
    for c in [
        json!({"op":"create_primitive","kind":"cube","name":"a","size":0.01}),
        json!({"op":"set_modifiers","object":"a","modifiers":[
            {"type":"skin","points":[[0,0,0],[1,0,0]],"radius":0.5},
            {"type":"remesh","voxel_size":0.05}, copies(8)]}),
        apply.clone(),
    ] {
        ok(&mut s, c);
    }
    refused_by(&mut s, apply.clone(), "object");
    ok(&mut s, json!({"op":"set_limits","max_faces":50000}));
    ok(&mut s, apply);
    assert!(held(&s) > 15_000);
    assert_eq!(s.total_faces(), held(&s));
}

#[cfg(feature = "decimate")]
#[test]
fn what_a_live_stage_held_back_is_checked_on_undo() {
    let mut s = Session::new();
    for c in [
        json!({"op":"create_primitive","kind":"uv_sphere","name":"a","segments":32,"rings":16}),
        json!({"op":"set_modifiers","object":"a","modifiers":[copies(4)]}),
    ] {
        ok(&mut s, c);
    }
    let was = state(&s).0;
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"a","index":0,"modifier":{"type":"decimate","ratio":0.01}}),
    );
    ok(&mut s, json!({"op":"set_limits","max_faces":1000}));
    let undo = json!({"op":"undo"});
    refused_by(&mut s, undo.clone(), "object");
    let r = run(&mut s, undo.clone());
    let hint = r["error"]["hint"].as_str().unwrap();
    assert!(
        hint.ends_with("raise max_faces with set_limits, then undo again"),
        "{r}"
    );
    ok(&mut s, json!({"op":"set_limits","max_faces":5000}));
    ok(&mut s, undo);
    assert!(state(&s).0 == was);
}

/// Each stack fits by itself; together they go over the session total.
#[cfg(feature = "decimate")]
#[test]
fn what_a_live_stage_held_back_is_checked_against_the_total() {
    let mut s = held_back("a", &[copies(8)]);
    s.set_max_total_faces(10_000);
    for n in ["b", "c"] {
        add_held_back(&mut s, n, &[copies(8)]);
    }
    let remove = |n: &str| json!({"op":"remove_modifier","object":n,"index":0});
    ok(&mut s, remove("a"));
    ok(&mut s, remove("b"));
    refused(&mut s, remove("c"));
}

/// The same when one object loses its live stage and another gets one in a
/// single step: the number of live stacks does not change.
#[cfg(feature = "decimate")]
#[test]
fn a_live_stage_lost_beside_a_new_one_is_checked_on_undo() {
    let mut s = held_back("a", &[copies(2)]);
    s.opts.batch_undo_step = true;
    let live = json!({"type":"decimate","ratio":0.01});
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"b","segments":32,"rings":16}),
    );
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"b","modifiers":[copies(8)]}),
    );
    ok(
        &mut s,
        json!([{"op":"remove_modifier","object":"a","index":0},
            {"op":"add_modifier","object":"b","index":0,"modifier":live}]),
    );
    total_limit(&mut s, 3000);
    refused(&mut s, json!({"op":"undo"}));
}

/// A step back over a rename still knows which stack was live.
#[cfg(feature = "decimate")]
#[test]
fn a_live_stage_lost_under_another_name_is_checked_on_undo() {
    let mut s = Session::new();
    s.opts.batch_undo_step = true;
    for c in [
        json!({"op":"create_primitive","kind":"uv_sphere","name":"a","segments":32,"rings":16}),
        json!({"op":"set_modifiers","object":"a","modifiers":[copies(8)]}),
        json!([{"op":"rename_object","object":"a","name":"b"},
            {"op":"add_modifier","object":"b","index":0,"modifier":{"type":"decimate","ratio":0.01}}]),
        json!({"op":"set_limits","max_faces":3000}),
    ] {
        ok(&mut s, c);
    }
    refused_by(&mut s, json!({"op":"undo"}), "object");
}

/// Taking a refused command back has no limit of its own: an array that was
/// over `max_faces` before any live stage came is not cut then, and what
/// follows is not refused for it.
#[cfg(feature = "decimate")]
#[test]
fn an_array_over_the_limit_is_put_back_whole() {
    let mut s = Session::new();
    for c in [
        json!({"op":"create_primitive","kind":"uv_sphere","name":"a"}),
        json!({"op":"set_modifiers","object":"a","modifiers":[copies(8)]}),
        json!({"op":"subdivide","object":"a","levels":1}),
        json!({"op":"subdivide","object":"a","levels":1}),
        json!({"op":"set_limits","max_faces":5000}),
    ] {
        ok(&mut s, c);
    }
    let was = state(&s);
    // (A triangle at a pole becomes three quads.)
    assert_eq!(held(&s), 15_360);
    let far = json!({"op":"set_modifiers","object":"a","modifiers":[
        {"type":"decimate","ratio":0.01}, {"type":"array","count":8,"offset":[2e8,0,0]}]});
    let e = refused_directly(&mut s, &far);
    assert!(e.contains("outside ±1e9"), "{e}");
    assert!(state(&s) == was);
    assert_eq!(s.object("a").unwrap().modifiers.face_limit(), None);
    let r = run(&mut s, far);
    assert_eq!(r["error"]["field"], "result", "{r}");
    assert!(state(&s) == was);
    assert_eq!(s.object("a").unwrap().modifiers.face_limit(), None);
    ok(
        &mut s,
        json!({"op":"set_visibility","object":"a","hidden":true}),
    );
}

/// A refused command leaves an object the very one its checkpoint holds:
/// `restore` finds nothing to do then and makes no undo step (a session
/// file does not log what was refused, and must replay the same way).
#[test]
fn a_refused_command_does_not_part_an_object_from_its_checkpoint() {
    let mut s = Session::new();
    for c in [
        json!({"op":"create_primitive","kind":"cube","name":"a"}),
        json!({"op":"checkpoint","name":"cp"}),
    ] {
        ok(&mut s, c);
    }
    let r = run(
        &mut s,
        json!({"op":"set_modifiers","object":"a","modifiers":[{"type":"array","count":8,"offset":[2e8,0,0]}]}),
    );
    assert_eq!(r["error"]["field"], "result", "{r}");
    let r = ok(&mut s, json!({"op":"restore","name":"cp"}));
    assert!(r["warnings"].to_string().contains("nothing changed"), "{r}");
    assert_eq!(s.history().undo, 1);
}

/// The same for the objects inside the steps: one that the first step puts
/// back is changed by the second, and must be the checkpoint's again after
/// both are refused.
#[cfg(feature = "decimate")]
#[test]
fn refused_steps_do_not_part_the_history_from_its_checkpoint() {
    let limit = |n: u32| json!({"op":"set_limits","max_faces":n});
    let commands = [
        json!({"op":"create_primitive","kind":"uv_sphere","name":"a"}),
        json!({"op":"set_modifiers","object":"a","modifiers":[copies(8)]}),
        json!({"op":"add_modifier","object":"a","index":0,"modifier":{"type":"decimate","ratio":0.1}}),
        json!({"op":"checkpoint","name":"cp"}),
        json!({"op":"subdivide","object":"a","levels":1}),
        limit(500),
        json!({"op":"undo","steps":2}),
        limit(200_000),
        json!({"op":"undo"}),
        json!({"op":"restore","name":"cp"}),
        json!({"op":"undo"}),
    ];
    let (mut s, mut again) = (Session::new(), Session::new());
    for (i, c) in commands.iter().enumerate() {
        if i == 6 {
            refused_by(&mut s, c.clone(), "object");
        } else {
            ok(&mut s, c.clone());
            ok(&mut again, c.clone());
        }
        assert!(state(&s) == state(&again), "{c}");
    }
}

/// `a` had a boolean with `c`, a sphere of 128 faces or a cube of 6, and
/// `c` is the other one now.
#[cfg(feature = "boolean")]
fn had_an_operand(was_big: bool) -> Session {
    let c = |big: bool| {
        if big {
            json!({"op":"create_primitive","kind":"uv_sphere","name":"c","radius":0.3})
        } else {
            json!({"op":"create_primitive","kind":"cube","name":"c","size":0.4})
        }
    };
    let mut s = Session::new();
    for x in [
        json!({"op":"create_primitive","kind":"cube","name":"a","size":0.5}),
        c(was_big),
        json!({"op":"add_modifier","object":"a","modifier":{"type":"boolean","with":"c","mode":"difference"}}),
        json!({"op":"remove_modifier","object":"a","index":0}),
        json!({"op":"delete_object","object":"c"}),
        c(!was_big),
    ] {
        ok(&mut s, x);
        assert!(s.bindings_are_current());
    }
    let n = s.total_faces();
    total_limit(&mut s, n + 400);
    s
}

#[cfg(feature = "boolean")]
#[test]
fn a_new_entry_is_sized_by_its_operand_as_it_is_now() {
    let again = json!({"op":"add_modifier","object":"a","modifier":{"type":"boolean","with":"c","mode":"difference"}});
    // Taken for the cube it was, the sphere would get past the limit.
    refused(&mut had_an_operand(false), again.clone());
    // Taken for the sphere it was, the cube would be refused.
    ok(&mut had_an_operand(true), again.clone());
    // 0.7.0 took it for what it was: its logs still open.
    #[cfg(feature = "replay-060")]
    {
        let mut s = Session::new();
        s.set_replay_070(true);
        let mut from = had_an_operand(false);
        for x in [
            json!({"op":"create_primitive","kind":"cube","name":"a","size":0.5}),
            json!({"op":"create_primitive","kind":"cube","name":"c","size":0.4}),
            json!({"op":"add_modifier","object":"a","modifier":{"type":"boolean","with":"c","mode":"difference"}}),
            json!({"op":"remove_modifier","object":"a","index":0}),
            json!({"op":"delete_object","object":"c"}),
            json!({"op":"create_primitive","kind":"uv_sphere","name":"c","radius":0.3}),
        ] {
            ok(&mut s, x);
        }
        total_limit(&mut s, from.max_total_faces());
        ok(&mut s, again.clone());
        // The rest of the session by today's rules.
        s.set_replay_070(false);
        ok(
            &mut s,
            json!({"op":"remove_modifier","object":"a","index":0}),
        );
        refused(&mut s, again.clone());
        refused(&mut from, again);
    }
}

/// The array takes `a` out of the coordinate range, after its operand was
/// bound.
#[cfg(feature = "boolean")]
#[test]
fn a_refused_command_leaves_no_binding() {
    let mut s = had_an_operand(false);
    let c = json!({"op":"set_modifiers","object":"a","modifiers":[
        {"type":"shrinkwrap","target":"c"},
        {"type":"array","count":8,"offset":[2e8,0,0]}]});
    let e = refused_directly(&mut s, &c);
    assert!(e.contains("result"), "{e}");
    assert!(s.bindings_are_current());
    assert_eq!(run(&mut s, c)["ok"], false);
    assert!(s.bindings_are_current());
}

/// A command that names a linked object works on a plain copy of it. What
/// was bound from the object holds for the copy: a set of instances is no
/// operand, before and while it is copied.
#[cfg(feature = "boolean")]
#[test]
fn a_linked_operand_counts_the_same_while_a_command_runs() {
    let mut s = Session::new();
    for x in [
        json!({"op":"create_primitive","kind":"uv_sphere","name":"c","radius":0.3}),
        json!({"op":"duplicate","object":"c","name":"copy","linked":true}),
        json!({"op":"create_primitive","kind":"grid","name":"ground","nx":3,"ny":3}),
        json!({"op":"scatter","objects":["c"],"on":"ground","count":4,"name":"set"}),
        json!({"op":"create_primitive","kind":"cube","name":"a","size":0.5}),
        json!({"op":"set_modifiers","object":"a","modifiers":[
            {"type":"boolean","with":"copy","mode":"difference"},{"type":"boolean","with":"set","mode":"difference"}]}),
    ] {
        ok(&mut s, x);
    }
    let size = |s: &Session| {
        let a = s.object("a").unwrap();
        s.stack_prediction(&a.mesh, a.modifiers.entries(), &a.modifiers)
            .faces
    };
    let was = size(&s);
    let names = json!({"op":"join","objects":["copy","set"]});
    let names = super::Command::from_json(&names).unwrap();
    let (lifted, _) = s.lift_links(&names).unwrap();
    assert_eq!(lifted.len(), 2);
    assert_eq!(size(&s), was);
    s.restore_lifted(lifted);
    assert_eq!(size(&s), was);
}

/// An array over the limit that was renamed is not the new object with a
/// live stage that has its name since.
#[cfg(feature = "decimate")]
#[test]
fn a_new_object_under_an_old_name_is_not_what_it_was() {
    let mut s = Session::new();
    s.opts.batch_undo_step = true;
    for c in [
        json!({"op":"create_primitive","kind":"uv_sphere","name":"a"}),
        json!({"op":"set_modifiers","object":"a","modifiers":[copies(8)]}),
        json!({"op":"set_limits","max_faces":500}),
    ] {
        ok(&mut s, c);
    }
    let was = state(&s).0;
    ok(
        &mut s,
        json!([{"op":"rename_object","object":"a","name":"b"},
            {"op":"create_primitive","kind":"uv_sphere","name":"a"},
            {"op":"add_modifier","object":"a","modifier":{"type":"decimate","ratio":0.1}}]),
    );
    ok(&mut s, json!({"op":"undo"}));
    assert!(state(&s).0 == was);
}

/// Steps forward that are refused at the end are all taken back, under the
/// same low limits that refused them: also the first, which put a live stage
/// on an array that is over `max_faces` without it.
#[cfg(feature = "decimate")]
#[test]
fn refused_steps_forward_are_all_taken_back() {
    let mut s = Session::new();
    s.opts.batch_undo_step = true;
    for n in ["a", "b", "c"] {
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"uv_sphere","name":n}),
        );
    }
    let live = json!({"type":"decimate","ratio":1});
    let grow = |n: &str| json!({"op":"set_modifiers","object":n,"modifiers":[live, {"type":"subdivide","levels":2}]});
    for c in [
        json!({"op":"set_modifiers","object":"a","modifiers":[copies(40)]}),
        json!({"op":"add_modifier","object":"a","index":0,"modifier":live}),
        json!([grow("b"), grow("c")]),
        json!({"op":"undo","steps":2}),
        json!({"op":"set_limits","max_faces":3000}),
    ] {
        ok(&mut s, c);
    }
    assert_eq!(s.object("a").unwrap().evaluated().num_faces(), 5120);
    let n = s.total_faces();
    total_limit(&mut s, n + 100);
    refused(&mut s, json!({"op":"redo","steps":2}));
    assert_eq!((s.history().undo, s.history().redo), (4, 2));
}

/// Every other way to change a live stage or what it reads: refused and
/// taken back, or the object stays within `max_faces`.
#[cfg(feature = "decimate")]
#[test]
fn no_command_gets_a_live_stack_over_its_limit() {
    let sphere =
        json!({"op":"create_primitive","kind":"uv_sphere","name":"x","segments":32,"rings":16});
    let one = |c: Value| vec![c];
    let set = |k: &str, v: Value| {
        let mut c = json!({"op":"set_modifier","object":"a","index":0});
        c[k] = v;
        vec![c]
    };
    let checkpoint = json!({"op":"checkpoint","name":"cp"});
    let remove = |i: u32| json!({"op":"remove_modifier","object":"a","index":i});
    let recipes: Vec<(bool, Vec<Value>)> = vec![
        // (must the last command be refused, commands)
        (true, set("enabled", json!(false))),
        (true, set("modifier", json!({"type":"smooth"}))),
        (true, set("set", json!({"ratio":1}))),
        (
            true,
            one(json!({"op":"set_modifiers","object":"a","modifiers":[copies(90)]})),
        ),
        (
            false,
            one(json!({"op":"set_modifiers","object":"a","modifiers":[]})),
        ),
        (
            false,
            one(json!({"op":"move_modifier","object":"a","from":0,"to":2})),
        ),
        (
            false,
            one(json!({"op":"apply_modifier","object":"a","index":0})),
        ),
        (
            false,
            one(json!({"op":"apply_modifier","object":"a","all":true})),
        ),
        (
            false,
            one(json!({"op":"subdivide","object":"a","levels":1})),
        ),
        (
            false,
            one(json!({"op":"duplicate","object":"a","name":"b"})),
        ),
        (false, one(json!({"op":"delete_object","object":"t"}))),
        (
            false,
            one(json!({"op":"subdivide","object":"t","levels":4})),
        ),
        (
            false,
            vec![
                json!({"op":"rename_object","object":"t","name":"u"}),
                sphere,
            ],
        ),
        (
            false,
            vec![
                remove(2),
                json!({"op":"undo"}),
                json!({"op":"redo"}),
                json!({"op":"undo"}),
            ],
        ),
        (
            false,
            vec![checkpoint, remove(2), json!({"op":"restore","name":"cp"})],
        ),
        // The host's operand stage goes first, then the live one.
        (true, vec![remove(1), remove(0)]),
        (
            true,
            vec![json!({"op":"subdivide","object":"a","levels":1}), remove(0)],
        ),
    ];
    for (over, commands) in recipes {
        let mut s = held_back(
            "a",
            &[json!({"type":"shrinkwrap","target":"t"}), copies(90)],
        );
        for (i, c) in commands.iter().enumerate() {
            if over && i + 1 == commands.len() {
                refused_by(&mut s, c.clone(), "object");
            } else {
                ok(&mut s, c.clone());
            }
            for o in s.objects() {
                let n = o.evaluated().num_faces();
                assert!(n <= 5000, "{c}: {} has {n} faces", o.name);
            }
            assert_eq!(s.total_faces(), held(&s), "{c}");
        }
    }
}

/// A stack that never was live gets no stage limit, also when the limit is
/// lowered to less than it makes.
#[test]
fn stacks_without_live_stages_are_left_alone() {
    let mut s = Session::new();
    for c in [
        json!({"op":"create_primitive","kind":"uv_sphere","name":"a","segments":32,"rings":16}),
        json!({"op":"set_modifiers","object":"a","modifiers":[{"type":"smooth"}, copies(8)]}),
        json!({"op":"subdivide","object":"a","levels":1}),
        json!({"op":"set_limits","max_faces":5000}),
        json!({"op":"remove_modifier","object":"a","index":0}),
        json!({"op":"undo"}),
        json!({"op":"redo"}),
    ] {
        ok(&mut s, c);
    }
    let o = s.object("a").unwrap();
    assert_eq!(o.modifiers.face_limit(), None);
    assert!(o.evaluated().num_faces() > 10_000);
}

/// The stage limit belongs to live stacks: it goes with the last live entry.
#[test]
fn applying_the_last_live_entry_clears_the_stage_limit() {
    let mut s = Session::new();
    for c in [
        json!({"op":"create_primitive","kind":"cube","name":"a","size":0.2}),
        json!({"op":"set_modifiers","object":"a","modifiers":[
            {"type":"remesh","voxel_size":0.05},
            {"type":"array","count":2,"offset":[1,0,0]}]}),
    ] {
        ok(&mut s, c);
    }
    assert!(s.object("a").unwrap().modifiers.face_limit().is_some());
    ok(
        &mut s,
        json!({"op":"apply_modifier","object":"a","index":0}),
    );
    let o = s.object("a").unwrap();
    assert_eq!((o.modifiers.len(), o.modifiers.face_limit()), (1, None));
    assert_eq!(s.total_faces(), held(&s));
}

/// Each command that can make live stages grow is taken back whole.
#[test]
fn a_command_refused_for_its_live_stages_changes_nothing() {
    let mut s = Session::new();
    s.set_max_faces(2800);
    s.set_max_total_faces(3200);
    let fine = json!({"type":"remesh","voxel_size":0.05});
    for c in [
        json!({"op":"curve_create","name":"path","splines":[{"points":[[0,0,0],[0.2,0,0]]}]}),
        json!({"op":"create_primitive","kind":"cube","name":"a","size":1}),
        json!({"op":"add_modifier","object":"a","modifier":fine}),
        json!({"op":"create_primitive","kind":"cube","name":"b","size":1}),
        json!({"op":"create_primitive","kind":"cube","name":"c","size":0.2}),
        json!({"op":"add_modifier","object":"c","modifier":fine}),
        json!({"op":"create_primitive","kind":"cube","name":"host","size":0.2}),
        json!({"op":"set_modifiers","object":"host","modifiers":[
            {"type":"curve_deform","curve":"path","stretch":true,"bounds":true}, fine]}),
        // Its remesh is over `max_faces` and skipped.
        json!({"op":"create_primitive","kind":"cube","name":"d","size":0.01}),
        json!({"op":"set_modifiers","object":"d","modifiers":[
            {"type":"skin","points":[[0,0,0],[1,0,0]],"radius":0.5},
            {"type":"remesh","voxel_size":0.04}]}),
    ] {
        ok(&mut s, c);
    }
    for c in [
        json!({"op":"add_modifier","object":"b","modifier":fine}),
        json!({"op":"set_modifiers","object":"b","modifiers":[fine]}),
        json!({"op":"set_modifier","object":"c","index":0,"modifier":{"type":"remesh","voxel_size":0.012}}),
        json!({"op":"transform","object":"c","target":"object","scale":4}),
        json!({"op":"curve_edit","object":"path","splines":[{"points":[[0,0,0],[4,0,0]]}]}),
        json!({"op":"set_limits","max_faces":16000000,"default_reply":"brief"}),
        json!({"op":"set_limits","max_faces":16000000,"max_total_faces":3500}),
    ] {
        refused(&mut s, c);
    }
    // The history and checkpoints do not hold the limits: a step back is
    // refused under a lower one, and is the same step once it is raised.
    ok(&mut s, json!({"op":"checkpoint","name":"cp"}));
    let was = (state(&s).0, held(&s));
    ok(&mut s, json!({"op":"delete_object","object":"a"}));
    let gone = state(&s).0;
    let limit = |s: &mut Session, n: u64| ok(s, json!({"op":"set_limits","max_total_faces":n}));
    limit(&mut s, 1000);
    for c in [json!({"op":"undo"}), json!({"op":"restore","name":"cp"})] {
        refused(&mut s, c.clone());
        let r = run(&mut s, c.clone());
        let hint = format!(
            "raise max_total_faces with set_limits, then {} again",
            c["op"].as_str().unwrap()
        );
        assert!(r["error"]["hint"].as_str().unwrap().ends_with(&hint), "{r}");
    }
    limit(&mut s, 3200);
    ok(&mut s, json!({"op":"undo"}));
    assert!((state(&s).0, held(&s)) == was);
    ok(&mut s, json!({"op":"redo"}));
    assert!(state(&s).0 == gone);
    ok(&mut s, json!({"op":"restore","name":"cp"}));
    assert!((state(&s).0, held(&s)) == was);
}

/// Growth that does not come from a live stage is treated as it always was:
/// hosts of a boolean operand may grow past the total, with a warning,
/// whether or not the scene has a live stage elsewhere.
#[cfg(all(feature = "boolean", feature = "decimate"))]
#[test]
fn other_growth_is_not_refused_for_a_live_stage() {
    let mut counts = Vec::new();
    for live in [false, true] {
        let mut s = Session::new();
        ok(&mut s, json!({"op":"set_limits","max_total_faces":3000}));
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"cube","name":"cut","size":0.3}),
        );
        for i in 0..4 {
            let n = format!("o{i}");
            ok(
                &mut s,
                json!({"op":"create_primitive","kind":"cube","name":n,"size":1}),
            );
            ok(
                &mut s,
                json!({"op":"add_modifier","object":n,"modifier":{"type":"boolean","with":"cut","mode":"difference"}}),
            );
        }
        if live {
            ok(
                &mut s,
                json!({"op":"create_primitive","kind":"cube","name":"live","size":1}),
            );
            ok(
                &mut s,
                json!({"op":"add_modifier","object":"live","modifier":{"type":"decimate","ratio":1}}),
            );
        }
        let r = ok(&mut s, json!({"op":"subdivide","object":"cut","levels":3}));
        assert!(
            r["warnings"].to_string().contains("boolean operand grew"),
            "{r}"
        );
        counts.push(s.total_faces() - if live { 12 } else { 0 });
    }
    assert!(counts[0] > 3000);
    assert_eq!(counts[0], counts[1]);
}

/// So do edits that make a live remesh grow, and copies of its object.
#[test]
fn edits_and_copies_of_live_stages_keep_to_the_session_total() {
    for linked in [false, true] {
        let mut s = Session::new();
        s.set_max_faces(5000);
        s.set_max_total_faces(20_000);
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"cube","name":"a","size":0.2}),
        );
        ok(
            &mut s,
            json!({"op":"set_modifiers","object":"a","modifiers":[
                {"type":"skin","points":[[0,0,0],[1,0,0]],"radius":0.3},
                {"type":"remesh","voxel_size":0.06}]}),
        );
        let one = held(&s);
        assert!(one > 500, "{one}");
        let mut refused = false;
        for i in 0..60 {
            let r = run(
                &mut s,
                json!({"op":"duplicate","object":"a","name":format!("b{i}"),"linked":linked}),
            );
            assert_eq!(s.total_faces(), held(&s));
            assert!(held(&s) <= 20_000);
            refused |= r["ok"] == false;
        }
        // (A linked copy shares one mesh, or has no stack to share.)
        assert!(refused || held(&s) <= one * 2, "linked {linked}");
    }
    // Growing by scale: each command is refused, not the next one.
    let mut s = Session::new();
    s.set_max_faces(5000);
    s.set_max_total_faces(12_000);
    let mut bad = 0;
    for i in 0..8 {
        let n = format!("o{i}");
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"cube","name":n,"size":0.2}),
        );
        ok(
            &mut s,
            json!({"op":"set_modifiers","object":n,"modifiers":[{"type":"remesh","voxel_size":0.1}]}),
        );
        let r = run(
            &mut s,
            json!({"op":"transform","object":n,"target":"object","scale":[12,12,12]}),
        );
        assert_eq!(s.total_faces(), held(&s));
        assert!(held(&s) <= 12_000, "{}", held(&s));
        if r["ok"] == false {
            bad += 1;
            assert_eq!(r["error"]["code"], "budget_exceeded", "{r}");
        }
    }
    assert!(bad > 0 && bad < 8, "{bad}");
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        ((self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) % n as u64) as usize
    }
    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
    /// In `lo..hi`; now and then a value no one should send.
    fn num(&mut self, lo: f64, hi: f64) -> Value {
        const ODD: [f64; 12] = [
            0.0, -1.0, 1e-45, 1e-30, 1e-7, 1e9, -1e9, 2e9, 1e30, 1e39, -1e-12, 1e300,
        ];
        if self.one_in(40) {
            return json!(ODD[self.below(ODD.len())]);
        }
        json!((lo + (hi - lo) * self.below(1 << 20) as f64 / f64::from(1 << 20)) as f32)
    }
    fn flag(&mut self) -> Value {
        json!(self.one_in(2))
    }
    /// The skeleton fields of `skin_mesh` and the skin modifier.
    fn skeleton(&mut self, c: &mut Value) {
        let n = 1 + self.below(9);
        let whole = self.one_in(3);
        c["points"] = (0..n)
            .map(|_| {
                // On whole numbers now and then: right angles, equal points.
                let p: Vec<Value> = (0..3)
                    .map(|_| {
                        if whole {
                            json!(self.below(3))
                        } else {
                            self.num(-2.0, 2.0)
                        }
                    })
                    .collect();
                json!(p)
            })
            .collect();
        if !self.one_in(4) {
            c["edges"] = (0..self.below(2 * n))
                .map(|_| json!([self.below(n), self.below(n + 1)]))
                .collect();
            if !self.one_in(3) {
                // A tree: every point once.
                c["edges"] = (1..n).map(|i| json!([self.below(i), i])).collect();
            }
        }
        c["radius"] = self.num(0.01, 0.6);
        if self.one_in(3) {
            c["radii"] = (0..if self.one_in(20) { n + 1 } else { n })
                .map(|_| self.num(0.01, 0.6))
                .collect();
        }
        c["even"] = self.flag();
    }
    fn remesh(&mut self, c: &mut Value) {
        c["voxel_size"] = self.num(0.05, 0.7);
        if self.one_in(3) {
            c["adaptivity"] = self.num(0.0, 1.0);
        }
        if self.one_in(3) {
            c["project"] = self.flag();
        }
    }
    fn command(&mut self, objects: &[String]) -> Value {
        let o = objects[self.below(objects.len())].clone();
        match self.below(9) {
            0..=2 => {
                let mut c = json!({"op":"remesh","object":o});
                self.remesh(&mut c);
                c
            }
            3 | 4 => {
                let mut c = json!({"op":"skin_mesh"});
                self.skeleton(&mut c);
                if self.one_in(3) {
                    c["skeleton"] = json!(format!("bones{}", self.below(1000)));
                }
                c
            }
            5..=7 => {
                let mut m = match self.below(3) {
                    0 => json!({"type":"remesh"}),
                    1 => json!({"type":"decimate"}),
                    _ => json!({"type":"skin"}),
                };
                match m["type"].as_str() {
                    Some("remesh") => self.remesh(&mut m),
                    Some("skin") => self.skeleton(&mut m),
                    _ => {
                        let k = ["ratio", "triangles", "error"][self.below(3)];
                        m[k] = if k == "triangles" {
                            json!(self.below(400))
                        } else {
                            self.num(0.0, 1.0)
                        };
                        m["guard"] = self.flag();
                        m["lock_boundary"] = self.flag();
                    }
                }
                json!({"op":"set_modifiers","object":o,"modifiers":[m]})
            }
            _ => match self.below(4) {
                0 => json!({"op":"undo"}),
                1 => json!({"op":"delete_faces","object":o,"faces":[self.below(6)]}),
                2 => json!({"op":"apply_modifier","object":o,"index":0}),
                _ => {
                    let k = [self.num(-1.5, 1.5), self.num(0.2, 2.0), self.num(0.0, 2.0)];
                    json!({"op":"transform","object":o,"target":"object","scale":k})
                }
            },
        }
    }
}

/// 20,000 random commands, sizes from hostile to ordinary: each succeeds
/// or says why not and leaves only valid, finite meshes (closed ones where
/// that is promised); none takes long.
#[test]
fn random_remeshes_and_skins() {
    let mut r = Rng(0x9E37_79B9_7F4A_7C15);
    let (mut good, mut bad) = (0, std::collections::BTreeMap::<String, usize>::new());
    let start = std::time::Instant::now();
    for round in 0..1000 {
        let mut s = Session::new();
        // Not by command: undo would take the limits back.
        s.set_max_faces(3000);
        s.set_max_total_faces(12_000);
        let shapes = [
            json!({"kind":"cube","size":1}),
            json!({"kind":"ico_sphere","radius":0.8,"subdivisions":2}),
            json!({"kind":"grid","nx":4,"ny":4}),
            json!({"kind":"torus","segments":12,"rings":6}),
            json!({"kind":"cylinder","segments":9,"capped":false}),
        ];
        let mut c = shapes[r.below(shapes.len())].clone();
        c["op"] = json!("create_primitive");
        c["name"] = json!("a");
        ok(&mut s, c);
        for _ in 0..20 {
            let names: Vec<String> = s.objects().iter().map(|o| o.name.clone()).collect();
            let cmd = if names.is_empty() {
                json!({"op":"create_primitive","kind":"cube"})
            } else {
                r.command(&names)
            };
            let t = std::time::Instant::now();
            let out = run(&mut s, cmd.clone());
            assert!(t.elapsed().as_secs() < 20, "{:?}: {cmd}", t.elapsed());
            if out["ok"] == true {
                good += 1;
                for o in s.objects() {
                    for m in [&o.mesh, &*o.evaluated()] {
                        m.validate()
                            .unwrap_or_else(|e| panic!("round {round}: {e:?} after {cmd}"));
                        assert!(
                            m.positions().iter().flatten().all(|x| x.is_finite()),
                            "{cmd}"
                        );
                        assert!(m.num_faces() <= 3000, "{} faces: {cmd}", m.num_faces());
                    }
                }
                let made = match cmd["op"].as_str() {
                    Some("remesh") => s.object(cmd["object"].as_str().unwrap()),
                    Some("skin_mesh") => s.objects().last().map(|o| &**o),
                    _ => None,
                };
                if let Some(o) = made {
                    assert!(o.mesh.num_faces() > 0, "round {round}: empty after {cmd}");
                    assert!(
                        o.mesh.boundary_loops().is_empty(),
                        "round {round}: open after {cmd}"
                    );
                }
            } else {
                let e = &out["error"];
                assert_ne!(e["code"], "internal", "{cmd}: {out}");
                assert!(
                    e["message"].as_str().is_some_and(|m| m.len() > 10),
                    "{cmd}: {out}"
                );
                assert!(
                    !e.to_string().contains("(a bug)")
                        && !e.to_string().contains("voxel remesh failed"),
                    "{cmd}: {out}"
                );
                *bad.entry(format!("{} {} {}", cmd["op"], e["code"], e["field"]))
                    .or_default() += 1;
            }
        }
    }
    println!(
        "{good} succeeded in {:?}; refused: {bad:#?}",
        start.elapsed()
    );
    // Without decimate its stages and adaptive remeshes are refused.
    let least = if cfg!(feature = "decimate") {
        8000
    } else {
        5000
    };
    assert!(good > least, "{good}");
}
