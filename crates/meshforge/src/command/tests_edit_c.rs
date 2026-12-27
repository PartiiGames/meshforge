//! Wave-6 edit commands (`edge_slide`, `vertex_slide`, `transform` with a
//! proportional falloff, `bridge` chains / curves / merge, dissolve
//! delimits) through the command API.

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

fn err(s: &mut Session, cmd: Value) -> Value {
    let out = run(s, cmd.clone());
    assert_eq!(out["ok"], false, "command {cmd} should fail: {out}");
    out["error"].clone()
}

fn full(mut c: Value) -> Value {
    c["reply"] = json!("full");
    c
}

fn fields(s: &mut Session, cases: &[(Value, &str)]) {
    for (c, f) in cases {
        let before = s.objects().first().map(|o| o.mesh.clone());
        let e = err(s, c.clone());
        assert_eq!(e["field"], *f, "{c} {e}");
        assert_eq!(before, s.objects().first().map(|o| o.mesh.clone()), "{c}");
    }
}

/// A 4 x 4 grid of side 4 facing +Z: vertex `j * 5 + i` at
/// `(i - 2, j - 2, 0)`.
fn grid() -> Session {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":4,"ny":4,"size_x":4,"size_y":4}),
    );
    s
}

fn at(s: &Session, v: u32) -> [f32; 3] {
    s.objects()[0].mesh.position(VertId::new(v))
}

fn warned(r: &Value, what: &str) -> bool {
    r["warnings"]
        .as_array()
        .is_some_and(|w| w.iter().any(|x| x.as_str().unwrap().contains(what)))
}

#[test]
fn edge_slide_command() {
    let mut s = grid();
    let before = s.objects()[0].mesh.clone();
    let col = json!([[2, 7], [7, 12], [12, 17], [17, 22]]);
    let x0 = at(&s, 7);
    let c = full(json!({"op":"edge_slide","object":"g","edges":col,"factor":0.5,"toward":[1,0,0]}));
    let r = ok(&mut s, c);
    assert_eq!(r["moved_vertices"], 5, "{r}");
    assert!((at(&s, 7)[0] - x0[0] - 0.5).abs() < 1e-6);
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(s.objects()[0].mesh, before);
    // From a vertex selection; the unclamped slide passes the neighbour.
    ok(
        &mut s,
        json!({"op":"select","object":"g","select":{"vertices":[2,7,12,17,22]}}),
    );
    ok(
        &mut s,
        json!({"op":"edge_slide","object":"g","factor":-1.5,"clamp":false,"toward":[1,0,0]}),
    );
    assert!((at(&s, 7)[0] - x0[0] + 1.5).abs() < 1e-6);
    ok(&mut s, json!({"op":"undo"}));
    // An open border has one side only.
    let r = ok(
        &mut s,
        full(json!({"op":"edge_slide","object":"g","edges":[[0,5],[5,10]],"factor":-0.5})),
    );
    assert!(warned(&r, "open border"), "{r}");
    let r = ok(
        &mut s,
        full(json!({"op":"edge_slide","object":"g","edges":[[2,7]],"factor":0})),
    );
    assert!(warned(&r, "factor is 0"), "{r}");
    fields(
        &mut s,
        &[
            (
                json!({"op":"edge_slide","object":"g","edges":[],"factor":1}),
                "edges",
            ),
            (
                json!({"op":"edge_slide","object":"g","edges":[[2,7],[7,12],[6,7]],"factor":1}),
                "edges",
            ),
            (
                json!({"op":"edge_slide","object":"g","edges":[[2,7]],"factor":1001}),
                "factor",
            ),
            (
                json!({"op":"edge_slide","object":"g","edges":[[2,7]],"factor":1,"toward":[0,0,0]}),
                "toward",
            ),
            (
                json!({"op":"edge_slide","object":"g","edges":[[2,7]],"factor":1,"flipped":true}),
                "flipped",
            ),
        ],
    );
    let e = err(
        &mut s,
        json!({"op":"edge_slide","object":"g","edges":[[2,8]],"factor":1}),
    );
    assert_eq!(e["code"], "edge_not_found", "{e}");
    ok(
        &mut s,
        json!({"op":"select","object":"g","select":{"vertices":[2]}}),
    );
    let e = err(&mut s, json!({"op":"edge_slide","object":"g","factor":1}));
    assert_eq!(e["field"], "edges", "{e}");
}

#[test]
fn vertex_slide_command() {
    let mut s = grid();
    let p = at(&s, 12);
    let r = ok(
        &mut s,
        full(
            json!({"op":"vertex_slide","object":"g","vertices":[12],"toward":[1,0,0.1],"factor":0.25}),
        ),
    );
    assert_eq!(r["moved_vertices"], 1, "{r}");
    assert!((at(&s, 12)[0] - p[0] - 0.25).abs() < 1e-6);
    ok(&mut s, json!({"op":"undo"}));
    ok(
        &mut s,
        json!({"op":"vertex_slide","object":"g","edges":[[12,11]],"factor":0.5}),
    );
    assert!((at(&s, 12)[0] - p[0] + 0.5).abs() < 1e-6);
    ok(&mut s, json!({"op":"undo"}));
    fields(
        &mut s,
        &[
            (
                json!({"op":"vertex_slide","object":"g","vertices":[12],"factor":0.5}),
                "toward",
            ),
            (
                json!({"op":"vertex_slide","object":"g","vertices":[],"toward":[1,0,0],"factor":0.5}),
                "vertices",
            ),
            (
                json!({"op":"vertex_slide","object":"g","edges":[[12,11],[12,13]],"factor":0.5}),
                "edges",
            ),
            (
                json!({"op":"vertex_slide","object":"g","edges":[[12,11]],"toward":[1,0,0],"factor":0.5}),
                "toward",
            ),
            (
                json!({"op":"vertex_slide","object":"g","edges":[[12,11]],"vertices":[12],"factor":0.5}),
                "vertices",
            ),
        ],
    );
    let e = err(
        &mut s,
        json!({"op":"vertex_slide","object":"g","toward":[1,0,0],"factor":0.5}),
    );
    assert_eq!(e["code"], "empty_selection", "{e}");
}

#[test]
fn proportional_transform_command() {
    let mut s = grid();
    let before = s.objects()[0].mesh.clone();
    let c = |p: Value| {
        full(
            json!({"op":"transform","object":"g","vertices":[12],"translate":[0,1,0],"proportional":p}),
        )
    };
    // 9 vertices lie within 1.5 of the centre; those 1 away get the smooth
    // step of 1/3.
    let r = ok(&mut s, c(json!({"radius":1.5})));
    assert_eq!(r["moved_vertices"], 9, "{r}");
    assert!((at(&s, 12)[1] - 1.0).abs() < 1e-6);
    assert!((at(&s, 11)[1] - 0.259259).abs() < 1e-5);
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(s.objects()[0].mesh, before);
    let r = ok(
        &mut s,
        c(json!({"radius":1.5,"falloff":"constant","connected":true})),
    );
    assert_eq!(r["moved_vertices"], 9, "{r}");
    assert!((at(&s, 6)[1] - before.position(VertId::new(6))[1] - 1.0).abs() < 1e-6);
    ok(&mut s, json!({"op":"undo"}));
    fields(
        &mut s,
        &[
            (c(json!({"radius":0})), "proportional.radius"),
            (c(json!({"radius":-2})), "proportional.radius"),
        ],
    );
    assert_eq!(
        run(&mut s, c(json!({"radius":1,"falloff":"wobbly"})))["ok"],
        false
    );
    // Radius 1 by default: the four direct neighbours sit right on it.
    let r = ok(&mut s, full(c(json!({"falloff":"constant"}))));
    assert_eq!(r["moved_vertices"], 1, "{r}");
}

#[test]
fn bridge_chains_curves_and_merge() {
    let mut s = Session::new();
    // A strip of 6 quads: its two short ends join into a ring.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":6,"ny":2,"size_x":6,"size_y":2}),
    );
    let ends = json!([[0, 14], [6, 20]]);
    let before = s.objects()[0].mesh.clone();
    let r = ok(
        &mut s,
        full(json!({"op":"bridge","object":"g","chains":ends,"cuts":1})),
    );
    let m = &s.objects()[0].mesh;
    m.validate().unwrap();
    assert_eq!((m.num_faces(), m.num_vertices()), (16, 24), "{r}");
    assert_eq!(m.boundary_loops().len(), 2);
    assert_eq!(s.objects()[0].selection.ids.len(), 4);
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(s.objects()[0].mesh, before);
    let r = ok(
        &mut s,
        full(json!({"op":"bridge","object":"g","chains":ends,"merge":true,"merge_at":0})),
    );
    let m = &s.objects()[0].mesh;
    m.validate().unwrap();
    assert_eq!((m.num_faces(), m.num_vertices()), (12, 18), "{r}");
    ok(&mut s, json!({"op":"undo"}));
    let b = |x: Value| {
        let mut c = json!({"op":"bridge","object":"g","chains":ends});
        for (k, v) in x.as_object().unwrap() {
            c[k] = v.clone();
        }
        c
    };
    fields(
        &mut s,
        &[
            (b(json!({"loops":[0,6]})), "chains"),
            (b(json!({"twist":1})), "twist"),
            (b(json!({"merge_at":0.5})), "merge_at"),
            (b(json!({"merge":true,"merge_at":2})), "merge_at"),
            (b(json!({"merge":true,"cuts":1})), "cuts"),
            (b(json!({"cuts":1,"profile":101})), "profile"),
            (b(json!({"cuts":1,"smoothness":-1})), "smoothness"),
            (b(json!({"chains":[[0],[6,20]]})), "chains"),
            (b(json!({"chains":[[0,8],[6,20]]})), "chains"),
            (b(json!({"chains":[[0,14],[0,6]]})), "chains"),
            (b(json!({"chains":[[0,14],[6,13]],"merge":true})), "merge"),
            (b(json!({"chains":[[0,20,3],[6,20]]})), "chains"),
        ],
    );
    let r = ok(&mut s, full(b(json!({"interpolation":"path"}))));
    assert!(warned(&r, "with cuts 0"), "{r}");
    ok(&mut s, json!({"op":"undo"}));
    // Two holes of a tube bulged between.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"c","radius":1,"height":2,"segments":8,"capped":false}),
    );
    ok(&mut s, json!({"op":"delete_object","object":"g"}));
    let r = ok(
        &mut s,
        full(
            json!({"op":"bridge","object":"c","cuts":3,"interpolation":"surface","profile":0.5,"profile_shape":"sphere","smoothness":0.5}),
        ),
    );
    assert!(r["warnings"].as_array().is_none_or(|w| w.is_empty()), "{r}");
    s.objects()[0].mesh.validate().unwrap();
    assert_eq!(s.objects()[0].mesh.num_faces(), 8 + 32);
}

#[test]
fn dissolve_borders_and_delimits() {
    let mut s = grid();
    ok(
        &mut s,
        json!({"op":"dissolve","object":"g","vertices":[1,2,3]}),
    );
    let m = &s.objects()[0].mesh;
    assert_eq!((m.num_vertices(), m.num_faces()), (22, 13));
    ok(&mut s, json!({"op":"undo"}));
    ok(
        &mut s,
        json!({"op":"mark_seam","object":"g","edges":[[2,7],[7,12],[12,17],[17,22]]}),
    );
    let c = |d: Value| json!({"op":"limited_dissolve","object":"g","delimit":d});
    ok(&mut s, c(json!(["normal", "material"])));
    assert_eq!(s.objects()[0].mesh.num_faces(), 1);
    ok(&mut s, json!({"op":"undo"}));
    ok(&mut s, c(json!(["seam"])));
    assert_eq!(s.objects()[0].mesh.num_faces(), 2);
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(run(&mut s, c(json!(["edges"])))["ok"], false);
}
