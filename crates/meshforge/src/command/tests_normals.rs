//! The shading commands (`shade_*`, `mark_sharp`, `clear_sharp`,
//! `weighted_normals`, `recalculate_normals`, `flip_normals`,
//! `set_normals`) and their effect on `export_glb`.

use super::*;
use crate::attr::{AttrDomain, NORMAL};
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
    let r = ok(
        &mut s,
        json!({"op":"mark_sharp","object":"can","from_seams":true}),
    );
    assert_eq!(r["shading"]["sharp_edges"], 16, "{r}");
    // Subdivide keeps them (split in two).
    ok(&mut s, json!({"op":"subdivide","object":"can","levels":1}));
    assert_eq!(shading(&mut s, "can")["sharp_edges"], 32);
    // From the selection: the border of the bottom cap.
    ok(&mut s, json!({"op":"undo"}));
    ok(
        &mut s,
        json!({"op":"select","object":"can","select":{"tag":"bottom"}}),
    );
    let r = ok(&mut s, json!({"op":"mark_sharp","object":"can"}));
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
