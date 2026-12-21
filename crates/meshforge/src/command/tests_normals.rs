//! The shading commands (`shade_*`, `mark_sharp`, `clear_sharp`,
//! `weighted_normals`, `recalculate_normals`, `flip_normals`,
//! `set_normals`) and their effect on `export_glb`.

use super::*;
use crate::attr::{AttrDomain, NORMAL};
use crate::ops;
use serde_json::Value;

fn run(s: &mut Session, cmd: Value) -> Value {
    serde_json::from_str(&s.apply_json(&cmd.to_string())).unwrap()
}

fn ok(s: &mut Session, cmd: Value) -> Value {
    let out = run(s, cmd.clone());
    assert_eq!(out["ok"], true, "command {cmd} failed: {out}");
    out["result"].clone()
}

fn err(s: &mut Session, cmd: Value) -> Value {
    let out = run(s, cmd.clone());
    assert_eq!(out["ok"], false, "command {cmd} should fail: {out}");
    out["error"].clone()
}

fn boxed(s: &mut Session) {
    ok(
        s,
        json!({"op":"create_primitive","kind":"cube","name":"box"}),
    );
}

fn shading(s: &mut Session, name: &str) -> Value {
    ok(s, json!({"op":"query","object":name,"include":["shading"]}))["query"]["shading"].clone()
}

fn glb(s: &mut Session, extra: Value) -> String {
    let mut cmd = json!({"op":"export_glb","objects":["box"]});
    for (k, v) in extra.as_object().unwrap() {
        cmd[k] = v.clone();
    }
    ok(s, cmd)["glb_base64"].as_str().unwrap().to_string()
}

/// Positions and the corner normal layer, as bits.
fn bits(s: &Session, name: &str) -> Vec<u32> {
    let m = &s.object(name).unwrap().mesh;
    let mut out: Vec<u32> = m
        .vertices()
        .flat_map(|v| m.position(v))
        .map(f32::to_bits)
        .collect();
    if let Some(n) = m.attr(AttrDomain::Corner, NORMAL).and_then(|a| a.as_vec3()) {
        out.extend(n.iter().flatten().map(|x| x.to_bits()));
    }
    out
}

#[test]
fn untouched_object_exports_as_before() {
    let mut s = Session::new();
    boxed(&mut s);
    // The new default (`object`) is exactly the old one (`auto`, 30) until
    // a shading command runs.
    assert_eq!(
        glb(&mut s, json!({})),
        glb(&mut s, json!({"normals":"auto"}))
    );
    let q = shading(&mut s, "box");
    assert_eq!(q["sharp_edges"], 0);
    assert_eq!(q["flat_faces"], 0);
    assert_eq!(q["winding_conflicts"], 0);
}

#[test]
fn shade_flat_smooth_faces_selection_and_undo() {
    let mut s = Session::new();
    boxed(&mut s);
    let r = ok(&mut s, json!({"op":"shade_flat","object":"box"}));
    assert_eq!(r["shading"]["changed"], 6, "{r}");
    assert_eq!(r["shading"]["flat_faces"], 6);
    let r = ok(
        &mut s,
        json!({"op":"shade_smooth","object":"box","faces":[0, 1]}),
    );
    assert_eq!(r["shading"]["changed"], 2, "{r}");
    assert_eq!(r["shading"]["smooth_faces"], 2);
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(shading(&mut s, "box")["flat_faces"], 6);
    // Selection target.
    ok(
        &mut s,
        json!({"op":"select","object":"box","select":{"faces":[3]}}),
    );
    let r = ok(
        &mut s,
        json!({"op":"shade_smooth","object":"box","target":"selection"}),
    );
    assert_eq!(r["shading"]["changed"], 1, "{r}");
    // Faces and target together; bad face ids; empty selection.
    let e = err(
        &mut s,
        json!({"op":"shade_flat","object":"box","faces":[0],"target":"selection"}),
    );
    assert_eq!(e["field"], "target", "{e}");
    let e = err(
        &mut s,
        json!({"op":"shade_flat","object":"box","faces":[99]}),
    );
    assert_eq!(e["code"], "face_not_found", "{e}");
    ok(
        &mut s,
        json!({"op":"select","object":"box","select":{"none":true}}),
    );
    err(
        &mut s,
        json!({"op":"shade_flat","object":"box","target":"selection"}),
    );
    // Flat export: every corner of a face carries the face normal.
    let r = ok(&mut s, json!({"op":"shade_flat","object":"box"}));
    assert_eq!(r["shading"]["flat_faces"], 6);
    // Flat faces bind every computed mode, `smooth` included.
    assert_eq!(
        glb(&mut s, json!({})),
        glb(&mut s, json!({"normals":"smooth"}))
    );
    assert_eq!(
        glb(&mut s, json!({})),
        glb(&mut s, json!({"normals":"flat"}))
    );
}

#[test]
fn mark_sharp_ways_and_glb_round_trip() {
    let mut s = Session::new();
    boxed(&mut s);
    // Smooth first: on an object without shading state the box's edges
    // already look hard (auto smooth), so marking them would change nothing.
    ok(&mut s, json!({"op":"shade_smooth","object":"box"}));
    let r = ok(
        &mut s,
        json!({"op":"mark_sharp","object":"box","angle_deg":30}),
    );
    assert_eq!(r["shading"]["changed"], 12, "{r}");
    assert_eq!(r["shading"]["sharp_edges"], 12);
    let q = shading(&mut s, "box");
    assert_eq!(q["edges"].as_array().unwrap().len(), 12, "{q}");
    // A smooth box with every edge sharp shades like a flat one.
    ok(&mut s, json!({"op":"shade_smooth","object":"box"}));
    assert_eq!(
        glb(&mut s, json!({})),
        glb(&mut s, json!({"normals":"flat"}))
    );
    // Round trip: the sharp edges and the shading marker come back.
    let b64 = glb(&mut s, json!({}));
    ok(&mut s, json!({"op":"import_gltf","data":b64,"name":"back"}));
    let q = shading(&mut s, "back");
    assert_eq!(q["sharp_edges"], 12, "{q}");
    // Clear one by id pair, then all; undo the clear.
    let e0 = shading(&mut s, "box")["edges"][0].clone();
    let r = ok(
        &mut s,
        json!({"op":"clear_sharp","object":"box","edges":[e0]}),
    );
    assert_eq!(r["shading"]["changed"], 1, "{r}");
    let r = ok(
        &mut s,
        json!({"op":"clear_sharp","object":"box","all":true}),
    );
    assert_eq!(r["shading"]["sharp_edges"], 0, "{r}");
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(shading(&mut s, "box")["sharp_edges"], 11);
    // More than one source, and a bad angle.
    let e = err(
        &mut s,
        json!({"op":"mark_sharp","object":"box","angle_deg":30,"from_seams":true}),
    );
    assert!(e.to_string().contains("one of"), "{e}");
    let e = err(
        &mut s,
        json!({"op":"mark_sharp","object":"box","angle_deg":200}),
    );
    assert_eq!(e["field"], "angle_deg", "{e}");
}

#[test]
fn mark_sharp_from_seams_and_selection() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"can","segments":16}),
    );
    ok(
        &mut s,
        json!({"op":"mark_seam","object":"can","select":{"edges":"border","of":{"tag":"top"}}}),
    );
    // Without shading state the rim seams already look hard (auto
    // smooth): marking them changes nothing and leaves no state.
    let r = ok(
        &mut s,
        json!({"op":"mark_sharp","object":"can","from_seams":true}),
    );
    assert!(warned(&r, "already sharp"), "{r}");
    assert!(!ops::has_shading(mesh_of(&s, "can")));
    ok(&mut s, json!({"op":"shade_smooth","object":"can"}));
    let r = ok(
        &mut s,
        json!({"op":"mark_sharp","object":"can","from_seams":true}),
    );
    assert_eq!(r["shading"]["changed"], 16, "{r}");
    assert_eq!(r["shading"]["sharp_edges"], 16, "{r}");
    // Subdivide keeps them (split in two).
    ok(&mut s, json!({"op":"subdivide","object":"can","levels":1}));
    assert_eq!(shading(&mut s, "can")["sharp_edges"], 32);
    // From the selection: the border of the bottom cap; again, already
    // sharp.
    ok(&mut s, json!({"op":"undo"}));
    ok(
        &mut s,
        json!({"op":"select","object":"can","select":{"tag":"bottom"}}),
    );
    let r = ok(&mut s, json!({"op":"mark_sharp","object":"can"}));
    assert_eq!(r["shading"]["changed"], 16, "{r}");
    assert_eq!(r["shading"]["sharp_edges"], 32, "{r}");
    let r = ok(&mut s, json!({"op":"mark_sharp","object":"can"}));
    assert!(warned(&r, "already sharp"), "{r}");
    assert_eq!(r["shading"]["sharp_edges"], 32, "{r}");
}

#[test]
fn auto_smooth_matches_mark_by_angle() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"can","segments":32}),
    );
    let r = ok(
        &mut s,
        json!({"op":"shade_auto_smooth","object":"can","angle_deg":30}),
    );
    // 32 rim edges at each cap; the side's 11.25-degree edges stay smooth.
    assert_eq!(r["shading"]["sharp_edges"], 64, "{r}");
    assert_eq!(r["shading"]["flat_faces"], 0);
    let e = err(
        &mut s,
        json!({"op":"shade_auto_smooth","object":"can","angle_deg":-1}),
    );
    assert_eq!(e["field"], "angle_deg", "{e}");
}

#[test]
fn weighted_normals_store_custom_normals_and_validate() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"can","segments":32}),
    );
    let r = ok(
        &mut s,
        json!({"op":"weighted_normals","object":"can","mode":"face_area","weight":100}),
    );
    assert_eq!(r["shading"]["custom_normals"], true, "{r}");
    // Weight 100: the big cap wins at every rim vertex, so the rim's cap
    // corners take the cap's normal.
    let m = &s.object("can").unwrap().mesh;
    let n = m
        .attr(AttrDomain::Corner, NORMAL)
        .unwrap()
        .as_vec3()
        .unwrap();
    let mut caps = 0;
    for f in m.faces() {
        if m.face_degree(f) == 32 {
            let fnrm = m.face_normal(f);
            for h in m.face_halfedges(f) {
                let d: f32 = (0..3).map(|k| n[h.index()][k] * fnrm[k]).sum();
                assert!(d > 0.9999, "{:?} vs {fnrm:?}", n[h.index()]);
                caps += 1;
            }
        }
    }
    assert_eq!(caps, 64);
    for (k, bad) in [
        ("weight", json!(0)),
        ("weight", json!(101)),
        ("threshold", json!(-1.0)),
    ] {
        let mut cmd = json!({"op":"weighted_normals","object":"can"});
        cmd[k] = bad;
        assert_eq!(err(&mut s, cmd)["field"], k);
    }
    // A geometry edit drops them.
    ok(&mut s, json!({"op":"subdivide","object":"can","levels":1}));
    assert_eq!(shading(&mut s, "can")["custom_normals"], false);
}

#[test]
fn flip_and_recalculate() {
    let mut s = Session::new();
    boxed(&mut s);
    let r = ok(
        &mut s,
        json!({"op":"flip_normals","object":"box","faces":[0, 2]}),
    );
    assert_eq!(r["shading"]["flipped"], 2, "{r}");
    assert!(
        shading(&mut s, "box")["winding_conflicts"]
            .as_u64()
            .unwrap()
            > 0
    );
    let r = ok(&mut s, json!({"op":"recalculate_normals","object":"box"}));
    assert_eq!(r["shading"]["flipped"], 2, "{r}");
    assert_eq!(r["shading"]["regions"], 1);
    assert_eq!(shading(&mut s, "box")["winding_conflicts"], 0);
    let m = &s.object("box").unwrap().mesh;
    assert_eq!(m.num_vertices(), 8, "welded back together");
    assert_eq!(m.num_faces(), 6);
    // Inside turns all six; already consistent outside turns none.
    let r = ok(
        &mut s,
        json!({"op":"recalculate_normals","object":"box","inside":true}),
    );
    assert_eq!(r["shading"]["flipped"], 6, "{r}");
    ok(&mut s, json!({"op":"undo"}));
    let r = ok(&mut s, json!({"op":"recalculate_normals","object":"box"}));
    assert_eq!(r["shading"]["flipped"], 0, "{r}");
    // Whole-object flip and undo.
    let before = bits(&s, "box");
    ok(&mut s, json!({"op":"flip_normals","object":"box"}));
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(bits(&s, "box"), before);
}

#[test]
fn set_normals_ways_and_errors() {
    let mut s = Session::new();
    boxed(&mut s);
    let r = ok(
        &mut s,
        json!({"op":"set_normals","object":"box","direction":[0,2,0],"faces":[0]}),
    );
    assert_eq!(r["shading"]["custom_normals"], true, "{r}");
    let m = &s.object("box").unwrap().mesh;
    let n = m
        .attr(AttrDomain::Corner, NORMAL)
        .unwrap()
        .as_vec3()
        .unwrap();
    for h in m.face_halfedges(crate::FaceId::new(0)) {
        assert_eq!(n[h.index()], [0.0, 1.0, 0.0]);
    }
    // Exported as stored.
    let a = glb(&mut s, json!({}));
    assert_eq!(a, glb(&mut s, json!({"normals":"keep"})));
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"probe","radius":2}),
    );
    let r = ok(
        &mut s,
        json!({"op":"set_normals","object":"box","from_object":"probe"}),
    );
    assert_eq!(r["shading"]["custom_normals"], true, "{r}");
    let r = ok(
        &mut s,
        json!({"op":"set_normals","object":"box","clear":true}),
    );
    assert_eq!(r["shading"]["custom_normals"], false, "{r}");
    for cmd in [
        json!({"op":"set_normals","object":"box"}),
        json!({"op":"set_normals","object":"box","direction":[0,1,0],"clear":true}),
        json!({"op":"set_normals","object":"box","direction":[0,0,0]}),
        json!({"op":"set_normals","object":"box","from_object":"box"}),
        json!({"op":"set_normals","object":"box","clear":true,"faces":[0]}),
    ] {
        let e = err(&mut s, cmd.clone());
        assert!(e["field"].is_string(), "{cmd}: {e}");
    }
    let e = err(
        &mut s,
        json!({"op":"set_normals","object":"box","from_object":"nope"}),
    );
    assert_eq!(e["code"], "unknown_object", "{e}");
}

#[test]
fn replay_is_deterministic() {
    let cmds = [
        json!({"op":"create_primitive","kind":"cylinder","name":"can","segments":24}),
        json!({"op":"subdivide","object":"can","levels":1}),
        json!({"op":"shade_auto_smooth","object":"can","angle_deg":40}),
        json!({"op":"flip_normals","object":"can","faces":[1, 5, 9]}),
        json!({"op":"recalculate_normals","object":"can"}),
        json!({"op":"weighted_normals","object":"can","mode":"face_area_angle","weight":70,"keep_sharp":true}),
    ];
    let play = || {
        let mut s = Session::new();
        for c in &cmds {
            ok(&mut s, c.clone());
        }
        let g = ok(&mut s, json!({"op":"export_glb","objects":["can"]}))["glb_base64"].clone();
        (bits(&s, "can"), g)
    };
    assert_eq!(play(), play());
}

fn mesh_of<'a>(s: &'a Session, name: &str) -> &'a Mesh {
    &s.object(name).unwrap().mesh
}

fn warned(r: &Value, needle: &str) -> bool {
    r["warnings"]
        .as_array()
        .is_some_and(|w| w.iter().any(|x| x.as_str().is_some_and(|t| t.contains(needle))))
}

/// The vertex pair of the first edge of `m` for which `pick` holds.
fn edge_pair(m: &Mesh, pick: impl Fn(&Mesh, crate::EdgeId) -> bool) -> [u32; 2] {
    let e = m.edges().find(|&e| pick(m, e)).expect("an edge");
    let (a, b) = m.edge_vertices(e);
    [a.raw(), b.raw()]
}

#[test]
fn noop_shading_commands_leave_the_export_alone() {
    let mut s = Session::new();
    boxed(&mut s);
    let e0 = glb(&mut s, json!({}));
    // Nothing is marked: clearing every sharp edge changes nothing.
    let r = ok(&mut s, json!({"op":"clear_sharp","object":"box","all":true}));
    assert!(warned(&r, "nothing changed"), "{r}");
    assert!(!ops::has_shading(mesh_of(&s, "box")));
    assert_eq!(glb(&mut s, json!({})), e0, "byte-identical export");
    // Clearing a named edge that only looks hard (auto smooth) either.
    let pair = edge_pair(mesh_of(&s, "box"), |_, _| true);
    let r = ok(&mut s, json!({"op":"clear_sharp","object":"box","edges":[pair]}));
    assert!(warned(&r, "auto smoothed"), "{r}");
    assert_eq!(glb(&mut s, json!({})), e0);
    // Smoothing faces whose edges all look hard anyway (frozen as sharp).
    let r = ok(&mut s, json!({"op":"shade_smooth","object":"box","faces":[0]}));
    assert!(warned(&r, "nothing changed"), "{r}");
    assert!(!ops::has_shading(mesh_of(&s, "box")));
    assert_eq!(glb(&mut s, json!({})), e0);
    // No custom normals to clear.
    let r = ok(&mut s, json!({"op":"set_normals","object":"box","clear":true}));
    assert!(warned(&r, "nothing changed"), "{r}");
    assert!(!ops::has_shading(mesh_of(&s, "box")));
    assert_eq!(glb(&mut s, json!({})), e0);
}

/// The BIN chunk of a base64 GLB (positions, normals, UVs, indices: what
/// the file shows; the JSON chunk carries the shading extras).
fn glb_bin(b64: &str) -> Vec<u8> {
    let b = crate::io::base64::decode(b64).unwrap();
    let json = u32::from_le_bytes(b[12..16].try_into().unwrap()) as usize;
    let at = 20 + json;
    let len = u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize;
    assert_eq!(&b[at + 4..at + 8], b"BIN\0");
    b[at + 8..at + 8 + len].to_vec()
}

fn glb_of(s: &mut Session, name: &str) -> String {
    ok(s, json!({"op":"export_glb","objects":[name]}))["glb_base64"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn mark_sharp_freezes_the_auto_look() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"can","segments":32}),
    );
    let before = mesh_of(&s, "can").clone();
    let file0 = glb_bin(&glb_of(&mut s, "can"));
    let auto = ops::auto_hard_edges(&before, 30.0);
    assert_eq!(auto.len(), 64, "the two rims");
    // A side edge (between two quads): smooth under auto smooth.
    let pair = edge_pair(&before, |m, e| {
        let h = e.halfedge(0);
        let (f, g) = (m.face(h), m.face(h.twin()));
        f.zip(g)
            .is_some_and(|(f, g)| m.face_degree(f) == 4 && m.face_degree(g) == 4)
    });
    let r = ok(&mut s, json!({"op":"mark_sharp","object":"can","edges":[pair]}));
    assert_eq!(r["shading"]["changed"], 1, "{r}");
    assert_eq!(r["shading"]["sharp_edges"], 65, "{r}");
    let m = mesh_of(&s, "can");
    let marked = m
        .find_halfedge(VertId::new(pair[0]), VertId::new(pair[1]))
        .unwrap()
        .edge();
    for e in m.edges() {
        assert_eq!(m.is_sharp(e), e == marked || auto.contains(&e), "{e:?}");
    }
    // Every corner: auto smooth at 30 degrees with the marked edge hard.
    let mut hard = vec![false; before.halfedge_slots() / 2];
    hard[marked.index()] = true;
    let want = ops::corner_normals_with(&before, ops::NormalMode::Auto { angle_deg: 30.0 }, &hard);
    let now = ops::effective_normals(m);
    assert_eq!(now.len(), want.len());
    for (h, (a, b)) in now.iter().zip(&want).enumerate() {
        assert_eq!(a.map(f32::to_bits), b.map(f32::to_bits), "corner {h}");
    }
    // Clearing it again leaves the frozen auto look: the whole default
    // export writes the same positions, normals, UVs and indices.
    ok(&mut s, json!({"op":"clear_sharp","object":"can","edges":[pair]}));
    assert!(ops::has_shading(mesh_of(&s, "can")));
    assert_eq!(glb_bin(&glb_of(&mut s, "can")), file0, "frozen look = auto look");
    // On a box every edge already looks hard: marking one is a true no-op
    // that leaves no shading state.
    boxed(&mut s);
    let e0 = glb(&mut s, json!({}));
    let pair = edge_pair(mesh_of(&s, "box"), |_, _| true);
    let r = ok(&mut s, json!({"op":"mark_sharp","object":"box","edges":[pair]}));
    assert!(warned(&r, "already sharp"), "{r}");
    assert!(r["shading"]["changed"].is_null(), "nothing changed: {r}");
    assert_eq!(r["shading"]["sharp_edges"], 0, "{r}");
    assert!(!ops::has_shading(mesh_of(&s, "box")));
    assert_eq!(glb(&mut s, json!({})), e0, "byte-identical export");
}

/// With modifiers the auto look is that of the evaluated mesh, which a
/// freeze on the cage need not keep: a partial first change is refused
/// unless the evaluated look stays exact.
#[cfg(feature = "modifiers")]
#[test]
fn shading_start_on_modifiers_keeps_the_look_or_refuses() {
    let mut s = Session::new();
    for (name, modifier) in [
        ("bev", json!({"type":"bevel","width":0.1,"segments":1,"angle_deg":30})),
        ("sub", json!({"type":"subdivide","levels":1})),
    ] {
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"cube","name":name}),
        );
        ok(&mut s, json!({"op":"add_modifier","object":name,"modifier":modifier}));
        let file0 = glb_of(&mut s, name);
        // The cube's frozen edges are bevelled away / creased by subdivide.
        let e = err(&mut s, json!({"op":"shade_flat","object":name,"faces":[0]}));
        assert_eq!(e["field"], "object", "{name}: {e}");
        assert!(e.to_string().contains("modifiers"), "{name}: {e}");
        assert_eq!(glb_of(&mut s, name), file0, "{name}: untouched");
        // Setting every face first is allowed; then partial changes are.
        ok(&mut s, json!({"op":"shade_smooth","object":name}));
        ok(&mut s, json!({"op":"shade_flat","object":name,"faces":[0]}));
    }
    // A partial shade that changes no face stays a no-op (no check, no
    // refusal), also inside a batch.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"nop"}),
    );
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"nop","modifier":{"type":"subdivide","levels":1}}),
    );
    let out = s.apply_json(
        &json!([
            {"op":"shade_smooth","object":"nop","faces":[0]},
            {"op":"query","object":"nop","include":["shading"]}
        ])
        .to_string(),
    );
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    assert!(!ops::has_shading(mesh_of(&s, "nop")));
    // Clearing the named faces' edges would freeze a look subdivide does
    // not keep: refused.
    let e = err(
        &mut s,
        json!({"op":"shade_smooth","object":"nop","faces":[0],"keep_sharp_edges":false}),
    );
    assert_eq!(e["field"], "object", "{e}");
    assert!(!ops::has_shading(mesh_of(&s, "nop")));
    // An import that stores normals, with a modifier that keeps its edges:
    // the stored normals are dropped by the edit, so they must not fail the
    // check.
    let b64 = ok(
        &mut s,
        json!({"op":"export_glb","objects":["nop"],"normals":"smooth"}),
    )["glb_base64"]
        .as_str()
        .unwrap()
        .to_string();
    ok(&mut s, json!({"op":"import_gltf","data":b64,"name":"imp"}));
    assert!(mesh_of(&s, "imp").attr(AttrDomain::Corner, NORMAL).is_some());
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"imp","modifier":{"type":"transform","translate":[1,0,0]}}),
    );
    let r = ok(&mut s, json!({"op":"shade_flat","object":"imp","faces":[0]}));
    assert_eq!(r["shading"]["changed"], 1, "{r}");
    // A modifier that keeps the cage's edges keeps the frozen look exact.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"can","segments":32}),
    );
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"can","modifier":{"type":"transform","translate":[1,0,0]}}),
    );
    let pair = edge_pair(mesh_of(&s, "can"), |m, e| {
        let h = e.halfedge(0);
        let (f, g) = (m.face(h), m.face(h.twin()));
        f.zip(g)
            .is_some_and(|(f, g)| m.face_degree(f) == 4 && m.face_degree(g) == 4)
    });
    let r = ok(&mut s, json!({"op":"mark_sharp","object":"can","edges":[pair]}));
    assert_eq!(r["shading"]["changed"], 1, "{r}");
    // A bevel modifier keeps the stretch of a sharp edge it does not
    // replace: the side edge between the bevelled rims.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"rim","segments":32}),
    );
    ok(&mut s, json!({"op":"shade_smooth","object":"rim"}));
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"rim","modifier":{"type":"bevel","width":0.05,"segments":2,"angle_deg":30}}),
    );
    let pair = edge_pair(mesh_of(&s, "rim"), |m, e| {
        let h = e.halfedge(0);
        let (f, g) = (m.face(h), m.face(h.twin()));
        f.zip(g)
            .is_some_and(|(f, g)| m.face_degree(f) == 4 && m.face_degree(g) == 4)
    });
    ok(&mut s, json!({"op":"mark_sharp","object":"rim","edges":[pair]}));
    let ev = s.object("rim").unwrap().evaluated();
    assert!(ev.num_sharp() >= 1, "the side edge's middle stretch");
    // An unmarked one has none.
    ok(&mut s, json!({"op":"clear_sharp","object":"rim","all":true}));
    assert_eq!(s.object("rim").unwrap().evaluated().num_sharp(), 0);
}

#[test]
fn mark_sharp_drops_imported_normals_and_warns_on_custom_ones() {
    let mut s = Session::new();
    boxed(&mut s);
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"can","segments":32}),
    );
    // A plain export (no shading state): normals in the file, no marker.
    let b64 = ok(
        &mut s,
        json!({"op":"export_glb","objects":["can"],"normals":"smooth"}),
    )["glb_base64"]
        .as_str()
        .unwrap()
        .to_string();
    ok(&mut s, json!({"op":"import_gltf","data":b64,"name":"imp"}));
    assert!(mesh_of(&s, "imp").attr(AttrDomain::Corner, NORMAL).is_some());
    assert!(!ops::has_shading(mesh_of(&s, "imp")));
    // Mark an edge auto smooth shows smooth (one the look changes at).
    let auto = ops::auto_hard_edges(mesh_of(&s, "imp"), 30.0);
    let pair = edge_pair(mesh_of(&s, "imp"), |m, e| {
        !auto.contains(&e) && m.face(e.halfedge(0)).is_some() && m.face(e.halfedge(1)).is_some()
    });
    let r = ok(&mut s, json!({"op":"mark_sharp","object":"imp","edges":[pair]}));
    assert!(!warned(&r, "custom normals"), "{r}");
    let m = mesh_of(&s, "imp");
    assert!(m.attr(AttrDomain::Corner, NORMAL).is_none(), "recomputed");
    assert_eq!(m.num_sharp(), auto.len() + 1);
    // Custom normals (set_normals) win over sharp edges: a warning says so.
    let r = ok(
        &mut s,
        json!({"op":"set_normals","object":"box","direction":[0,1,0],"faces":[0]}),
    );
    assert_eq!(r["shading"]["custom_normals"], true);
    let pair = edge_pair(mesh_of(&s, "box"), |m, e| m.is_sharp(e));
    let r = ok(&mut s, json!({"op":"clear_sharp","object":"box","edges":[pair]}));
    assert!(warned(&r, "custom normals"), "{r}");
    assert_eq!(shading(&mut s, "box")["custom_normals"], true);
}

#[test]
fn flat_faces_round_trip_gltf() {
    let mut s = Session::new();
    boxed(&mut s);
    ok(&mut s, json!({"op":"shade_flat","object":"box","faces":[0, 2]}));
    let b64 = glb(&mut s, json!({}));
    ok(&mut s, json!({"op":"import_gltf","data":b64.clone(),"name":"back"}));
    // Two quads come back as four flat triangles.
    assert_eq!(shading(&mut s, "back")["flat_faces"], 4);
    ok(&mut s, json!({"op":"shade_flat","object":"box"}));
    let b64 = glb(&mut s, json!({}));
    ok(&mut s, json!({"op":"import_gltf","data":b64,"name":"all"}));
    let q = shading(&mut s, "all");
    assert_eq!(q["flat_faces"], 12, "{q}");
    assert_eq!(q["smooth_faces"], 0, "{q}");
}

#[test]
fn shade_smooth_faces_clears_only_their_sharp_edges() {
    let mut s = Session::new();
    boxed(&mut s);
    ok(&mut s, json!({"op":"shade_smooth","object":"box"}));
    ok(&mut s, json!({"op":"mark_sharp","object":"box","angle_deg":30}));
    assert_eq!(shading(&mut s, "box")["sharp_edges"], 12);
    ok(
        &mut s,
        json!({"op":"shade_smooth","object":"box","faces":[0],"keep_sharp_edges":false}),
    );
    assert_eq!(shading(&mut s, "box")["sharp_edges"], 8, "the face's four");
    ok(
        &mut s,
        json!({"op":"shade_smooth","object":"box","keep_sharp_edges":false}),
    );
    assert_eq!(shading(&mut s, "box")["sharp_edges"], 0);
}

/// Edits carry sharp edges where the edge is still there (followed by id,
/// or by position after a rebuild) and warn about the rest.
#[test]
fn edits_keep_sharp_edges_or_warn() {
    let sharp_box = || {
        let mut s = Session::new();
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"cube","name":"box","size":2}),
        );
        ok(&mut s, json!({"op":"shade_smooth","object":"box"}));
        ok(&mut s, json!({"op":"mark_sharp","object":"box","angle_deg":30}));
        s
    };
    // Extrude, delete and a merge that welds nothing keep all twelve.
    for cmd in [
        json!({"op":"extrude","object":"box","faces":[0],"distance":0.3}),
        json!({"op":"delete_faces","object":"box","faces":[0]}),
        json!({"op":"merge_by_distance","object":"box","distance":0.0001}),
    ] {
        let mut s = sharp_box();
        let r = ok(&mut s, cmd.clone());
        assert!(!warned(&r, "sharp edges"), "{cmd}: {r}");
        assert_eq!(mesh_of(&s, "box").num_sharp(), 12, "{cmd}");
    }
    // Bevelling one edge replaces it: kept where the edges survive, and a
    // warning for the rest.
    let mut s = sharp_box();
    let pair = edge_pair(mesh_of(&s, "box"), |m, e| m.is_sharp(e));
    let r = ok(
        &mut s,
        json!({"op":"bevel","object":"box","edges":[pair],"width":0.2}),
    );
    let n = mesh_of(&s, "box").num_sharp();
    assert!(n >= 7, "most edges kept: {n}");
    assert!(n >= 12 || warned(&r, "sharp edges"), "{r}");
}

#[cfg(feature = "boolean")]
#[test]
fn boolean_keeps_untouched_sharp_edges() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"a","size":2}),
    );
    ok(&mut s, json!({"op":"shade_smooth","object":"a"}));
    ok(&mut s, json!({"op":"mark_sharp","object":"a","angle_deg":30}));
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"b","size":2,"center":[1,1,0]}),
    );
    let r = ok(
        &mut s,
        json!({"op":"boolean","object":"a","with":"b","mode":"difference"}),
    );
    let n = mesh_of(&s, "a").num_sharp();
    // The far edges survive at the same positions (at least the five
    // edges of the corner diagonal from the cut).
    assert!(n >= 5, "{n}: {r}");
    assert!(n >= 12 || warned(&r, "sharp edges"), "{r}");
}

#[cfg(feature = "decimate")]
#[test]
fn decimate_warns_about_collapsed_sharp_edges() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"a","segments":32,"rings":16}),
    );
    let r = ok(&mut s, json!({"op":"mark_sharp","object":"a","angle_deg":5}));
    let before = r["shading"]["sharp_edges"].as_u64().unwrap();
    assert!(before > 0, "{r}");
    let r = ok(&mut s, json!({"op":"decimate","object":"a","ratio":0.25}));
    let n = mesh_of(&s, "a").num_sharp() as u64;
    assert!(n >= before || warned(&r, "sharp edges"), "{n} of {before}: {r}");
}

#[test]
fn transfer_and_recalculate_have_budget_arms() {
    let mut s = Session::new();
    boxed(&mut s);
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"big","segments":32,"rings":16}),
    );
    ok(&mut s, json!({"op":"set_limits","max_faces":100}));
    let e = err(
        &mut s,
        json!({"op":"set_normals","object":"box","from_object":"big"}),
    );
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(e["field"], "from_object", "{e}");
    // Recalculate keeps the count: never refused, even over the limit.
    ok(&mut s, json!({"op":"recalculate_normals","object":"big"}));
}

/// `separate` rebuilds its parts outside the edit path: each part keeps
/// its sharp edges.
#[test]
fn separate_keeps_sharp_edges() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"a"}));
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"b","center":[3,0,0]}),
    );
    ok(&mut s, json!({"op":"join","objects":["a","b"],"name":"pair"}));
    ok(&mut s, json!({"op":"shade_smooth","object":"pair"}));
    let r = ok(&mut s, json!({"op":"mark_sharp","object":"pair","angle_deg":30}));
    assert_eq!(r["shading"]["sharp_edges"], 24, "{r}");
    ok(&mut s, json!({"op":"separate","object":"pair","by":"loose"}));
    assert_eq!(mesh_of(&s, "pair").num_sharp(), 12);
    assert_eq!(mesh_of(&s, "pair.1").num_sharp(), 12);
}

/// `tris_to_quads` (`sharp`, default true) keeps pairs apart across sharp
/// edges and between a flat and a smooth face; `sharp: false` joins them.
#[test]
fn tris_to_quads_respects_sharp_edges_and_flat_faces() {
    let tri_grid = |s: &mut Session| {
        ok(
            s,
            json!({"op":"create_primitive","kind":"grid","name":"g","nx":4,"ny":4}),
        );
        ok(s, json!({"op":"triangulate","object":"g"}));
        ok(s, json!({"op":"shade_smooth","object":"g"}));
        assert_eq!(mesh_of(s, "g").num_faces(), 32);
    };
    // Every interior edge sharp: nothing joins.
    let mut s = Session::new();
    tri_grid(&mut s);
    let m = mesh_of(&s, "g");
    let pairs: Vec<[u32; 2]> = m
        .edges()
        .filter(|&e| m.face(e.halfedge(0)).is_some() && m.face(e.halfedge(1)).is_some())
        .map(|e| {
            let (a, b) = m.edge_vertices(e);
            [a.raw(), b.raw()]
        })
        .collect();
    ok(&mut s, json!({"op":"mark_sharp","object":"g","edges":pairs}));
    ok(&mut s, json!({"op":"tris_to_quads","object":"g"}));
    assert_eq!(mesh_of(&s, "g").num_faces(), 32, "sharp edges kept apart");
    ok(&mut s, json!({"op":"undo"}));
    ok(&mut s, json!({"op":"tris_to_quads","object":"g","sharp":false}));
    assert_eq!(mesh_of(&s, "g").num_faces(), 16, "joined when asked");
    // Flat and smooth faces in a checkerboard (the triangle adjacency is
    // two-coloured): every neighbouring pair differs, nothing joins.
    let mut s = Session::new();
    tri_grid(&mut s);
    let m = mesh_of(&s, "g");
    let mut colour = vec![u8::MAX; m.face_slots()];
    let f0 = m.faces().next().unwrap();
    colour[f0.index()] = 0;
    let mut stack = vec![f0];
    while let Some(f) = stack.pop() {
        for h in m.face_halfedges(f) {
            if let Some(g) = m.face(h.twin()) {
                if colour[g.index()] == u8::MAX {
                    colour[g.index()] = 1 - colour[f.index()];
                    stack.push(g);
                }
                assert_ne!(colour[g.index()], colour[f.index()], "two-coloured");
            }
        }
    }
    let flat: Vec<u32> = m.faces().filter(|f| colour[f.index()] == 0).map(|f| f.raw()).collect();
    ok(&mut s, json!({"op":"shade_flat","object":"g","faces":flat}));
    ok(&mut s, json!({"op":"tris_to_quads","object":"g"}));
    assert_eq!(mesh_of(&s, "g").num_faces(), 32, "flat and smooth kept apart");
}

/// Brief replies keep the shading result.
#[test]
fn brief_reply_keeps_shading() {
    let mut s = Session::new();
    boxed(&mut s);
    let out: Value = serde_json::from_str(
        &s.apply_json(&json!({"op":"shade_flat","object":"box","reply":"brief"}).to_string()),
    )
    .unwrap();
    assert!(out.to_string().contains("flat_faces"), "{out}");
}
