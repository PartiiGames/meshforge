//! `tidy` and `boolean`'s `tidy` option: booleaned walls come back as clean
//! convex polygons with their tags and materials, and bevel on them is clean.

use super::*;
use serde_json::Value;

fn run(s: &mut Session, cmd: Value) -> Value {
    serde_json::from_str(&s.apply_json(&cmd.to_string())).unwrap()
}

fn ok(s: &mut Session, cmd: Value) -> Value {
    let out = run(s, cmd.clone());
    assert_eq!(out["ok"], true, "command {cmd} failed: {out}");
    out["result"].clone()
}

fn mesh<'a>(s: &'a Session, name: &str) -> &'a Mesh {
    &s.objects.iter().find(|o| o.name == name).unwrap().mesh
}

/// A 2 x 2 x 0.2 wall with a 0.8 x 0.8 window cut through it.
fn wall_with_window(s: &mut Session, tidy: Option<bool>) -> Value {
    ok(
        s,
        json!({"op":"create_primitive","kind":"cube","name":"wall","size":[2,2,0.2]}),
    );
    ok(
        s,
        json!({"op":"create_primitive","kind":"cube","name":"win","size":[0.8,0.8,1],"center":[0.1,0.2,0]}),
    );
    let mut b = json!({"op":"boolean","object":"wall","with":"win","mode":"difference"});
    if let Some(t) = tidy {
        b["tidy"] = json!(t);
    }
    let r = ok(s, b);
    ok(s, json!({"op":"delete_object","object":"win"}));
    r
}

fn front_faces(s: &mut Session) -> Vec<u64> {
    let r = ok(
        s,
        json!({"op":"select","object":"wall","select":{"tag":"front"}}),
    );
    r["selection"]["ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_u64().unwrap())
        .collect()
}

#[test]
fn boolean_tidies_by_default_and_keeps_tags() {
    let mut raw = Session::new();
    wall_with_window(&mut raw, Some(false));
    let mut s = Session::new();
    wall_with_window(&mut s, None);
    let (mr, mt) = (mesh(&raw, "wall"), mesh(&s, "wall"));
    assert!(mt.num_faces() < mr.num_faces());
    assert_eq!(mt.num_faces(), 16, "4 front + 4 back + 4 sides + 4 reveals");
    mt.validate().unwrap();
    assert!(mt.boundary_loops().is_empty());
    // The front is 4 quads around the window, still tagged front.
    let front = front_faces(&mut s);
    assert_eq!(front.len(), 4);
    let mt = mesh(&s, "wall");
    for &f in &front {
        assert_eq!(mt.face_degree(crate::FaceId::new(f as u32)), 4);
    }
    assert!(front_faces(&mut raw).len() >= 8);
    // The window reveals keep their cut_wall tag.
    let r = ok(
        &mut s,
        json!({"op":"select","object":"wall","select":{"tag":"cut_wall"}}),
    );
    assert_eq!(r["selection"]["count"], 4);
}

#[test]
fn tidy_op_reports_and_matches_boolean_tidy() {
    let mut s = Session::new();
    wall_with_window(&mut s, Some(false));
    let before = mesh(&s, "wall").num_faces();
    let r = ok(&mut s, json!({"op":"tidy","object":"wall"}));
    assert_eq!(r["renumbered"], true);
    assert_eq!(r["tidy"]["faces"][0], before);
    assert_eq!(r["tidy"]["faces"][1], 16);
    assert_eq!(r["tidy"]["tris"][1], 32);
    // Idempotent: a second tidy only warns.
    let r = ok(&mut s, json!({"op":"tidy","object":"wall","angle_deg":0.5}));
    assert!(r.get("renumbered").is_none_or(|x| x == false), "{r}");
    assert_eq!(r["tidy"]["faces"], json!([16, 16]));
    let w = r["warnings"].to_string();
    assert!(w.contains("nothing changed"), "{w}");
}

#[test]
fn tidy_maps_the_selection_and_rejects_bad_angles() {
    let mut s = Session::new();
    wall_with_window(&mut s, Some(false));
    let n = front_faces(&mut s).len();
    assert!(n >= 8);
    let r = ok(&mut s, json!({"op":"tidy","object":"wall"}));
    assert_eq!(r["selection"]["count"], 4, "{r}");
    for a in [-1.0, 31.0] {
        let out = run(&mut s, json!({"op":"tidy","object":"wall","angle_deg":a}));
        assert_eq!(out["ok"], false);
        assert_eq!(out["error"]["code"], "invalid_argument");
        assert_eq!(out["error"]["field"], "angle_deg");
        assert!(out["error"]["hint"].is_string(), "{out}");
    }
}

#[test]
fn bevelled_window_frame_is_clean_after_tidy() {
    // Bevel the window's front rim. On the tidied wall that is the 4 rim
    // edges, the wall faces stay planar and nothing is clamped; on the raw
    // boolean the rim is 10 sliver edges and the bevel has to shrink.
    let bevel = json!({"op":"bevel","object":"wall","select":{"edges":"between","a":{"tag":"front"},"b":{"tag":"cut_wall"}},"width":0.05,"segments":2});
    let mut s = Session::new();
    wall_with_window(&mut s, None);
    let r = ok(&mut s, bevel.clone());
    assert_eq!(r["edges"], 4, "{r}");
    assert!(r.get("warnings").is_none(), "{r}");
    let m = mesh(&s, "wall");
    m.validate().unwrap();
    assert!(m.boundary_loops().is_empty());
    assert_eq!(m.num_faces(), 24, "16 + 4 edges x 2 segments");
    // Every face but the bevel's own (round corners) stays flat.
    let users: Vec<String> = Vec::new();
    for f in m.faces() {
        if tags::face_tags(m, f, &users).iter().any(|t| t == "bevel") {
            continue;
        }
        let n = m.face_normal(f);
        let c = m.face_centroid(f);
        for v in m.face_vertices(f) {
            let d = crate::math::dot(crate::math::sub(m.position(v), c), n).abs();
            assert!(d < 1e-5, "face {f:?} non-planar by {d}");
        }
    }
    let mut raw = Session::new();
    wall_with_window(&mut raw, Some(false));
    let r = ok(&mut raw, bevel);
    assert!(r["edges"].as_u64().unwrap() > 4, "{r}");
}
