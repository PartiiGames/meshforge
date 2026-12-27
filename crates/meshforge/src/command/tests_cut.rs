//! `bisect`, `bridge`, `fill`, `grid_fill` and `dissolve` through the command API.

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

fn query(s: &mut Session, o: &str) -> Value {
    ok(
        s,
        json!({"op":"query","object":o,"include":["counts","volume","validate","tags"],"reply":"full"}),
    )["query"]
        .clone()
}

#[test]
fn bisect_clear_and_fill_closes_the_half() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"b","segments":32,"rings":16}),
    );
    let r = ok(
        &mut s,
        full(
            json!({"op":"bisect","object":"b","point":[0,0.1,0],"normal":[0,1,0],"clear_outer":true,"fill":true}),
        ),
    );
    assert!(r["warnings"].as_array().is_none_or(|w| w.is_empty()), "{r}");
    assert_eq!(r["selection"]["count"], 1, "{r}");
    assert!(!r["deleted_faces"].as_array().unwrap().is_empty());
    let q = query(&mut s, "b");
    assert_eq!(q["validate"]["valid"], true, "{q}");
    assert_eq!(q["closed"], true, "{q}");
    let v = q["volume"].as_f64().unwrap();
    assert!((v - 0.339).abs() < 0.01, "{v}");
    assert!(q["tags"].to_string().contains("cap"), "{q}");
    // Undo restores the sphere.
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(query(&mut s, "b")["counts"]["faces"], 32 * 16);
}

#[test]
fn bisect_warnings_and_errors() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c"}),
    );
    let r = ok(
        &mut s,
        json!({"op":"bisect","object":"c","point":[0,5,0],"normal":[0,1,0]}),
    );
    assert!(r["warnings"].to_string().contains("does not cross"), "{r}");
    let r = ok(
        &mut s,
        json!({"op":"bisect","object":"c","normal":[0,1,0],"fill":true}),
    );
    assert!(
        r["warnings"].to_string().contains("one side is cleared"),
        "{r}"
    );
    let e = err(&mut s, json!({"op":"bisect","object":"c","normal":[0,0,0]}));
    assert_eq!(e["code"], "invalid_argument");
    assert_eq!(e["field"], "normal");
    let e = err(
        &mut s,
        json!({"op":"bisect","object":"c","normal":[0,1,0],"point":[2e9,0,0]}),
    );
    assert_eq!(e["field"], "point");
    let e = err(
        &mut s,
        json!({"op":"bisect","object":"c","normal":[0,1,0],"threshold":-1}),
    );
    assert_eq!(e["field"], "threshold");
    let e = err(
        &mut s,
        json!({"op":"bisect","object":"nope","normal":[0,1,0]}),
    );
    assert_eq!(e["code"], "unknown_object");
}

#[test]
fn bisect_budget_counts_split_faces() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":20,"ny":20,"size_x":2,"size_y":2}),
    );
    ok(&mut s, json!({"op":"set_limits","max_faces":420}));
    let e = err(
        &mut s,
        json!({"op":"bisect","object":"g","point":[0.013,0,0],"normal":[1,0.3,0]}),
    );
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    ok(&mut s, json!({"op":"set_limits","max_faces":2000}));
    ok(
        &mut s,
        json!({"op":"bisect","object":"g","point":[0.013,0,0],"normal":[1,0.3,0]}),
    );
}

#[test]
fn bridge_fill_grid_fill_through_commands() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"t","capped":false,"segments":16}),
    );
    let e = err(&mut s, json!({"op":"grid_fill","object":"t"}));
    assert_eq!(e["field"], "loop_vertex");
    // Grid fill the bottom, triangle-fill the top: closed.
    let r = ok(
        &mut s,
        full(json!({"op":"grid_fill","object":"t","loop_vertex":0})),
    );
    assert_eq!(r["selection"]["count"], 16, "{r}");
    let r = ok(
        &mut s,
        full(json!({"op":"fill","object":"t","mode":"triangles"})),
    );
    assert_eq!(r["selection"]["count"], 14, "{r}");
    let q = query(&mut s, "t");
    assert_eq!(q["closed"], true, "{q}");
    assert_eq!(q["validate"]["valid"], true);
    let r = ok(&mut s, json!({"op":"fill","object":"t"}));
    assert!(r["warnings"].to_string().contains("no open loops"));
    // Bridge two loops; errors name their fields.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"b","capped":false,"segments":8}),
    );
    let e = err(&mut s, json!({"op":"bridge","object":"b","loops":[0,1]}));
    assert_eq!(e["field"], "loops");
    let e = err(&mut s, json!({"op":"bridge","object":"b","cuts":65}));
    assert_eq!(e["field"], "cuts");
    let r = ok(&mut s, full(json!({"op":"bridge","object":"b","cuts":2})));
    assert_eq!(r["selection"]["count"], 24, "{r}");
    assert_eq!(query(&mut s, "b")["closed"], true);
    // Closed now, with the band selected: that one region is refused.
    let e = err(&mut s, json!({"op":"bridge","object":"b"}));
    assert_eq!(e["field"], "faces");
}

#[test]
fn dissolve_and_limited_dissolve_through_commands() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":4,"ny":4,"size_x":4,"size_y":4}),
    );
    let r = ok(
        &mut s,
        full(json!({"op":"dissolve","object":"g","faces":[5,6,9,10]})),
    );
    assert_eq!(r["selection"]["count"], 1, "{r}");
    assert_eq!(r["counts"]["faces"], 13, "{r}");
    let e = err(
        &mut s,
        json!({"op":"dissolve","object":"g","faces":[0],"vertices":[0]}),
    );
    assert_eq!(e["code"], "invalid_argument");
    let e = err(
        &mut s,
        json!({"op":"dissolve","object":"g","edges":[[0,24]]}),
    );
    assert_eq!(e["code"], "edge_not_found");
    let r = ok(
        &mut s,
        json!({"op":"dissolve","object":"g","edges":[[1,6]]}),
    );
    assert!(r["warnings"].as_array().is_none_or(|w| w.is_empty()), "{r}");
    let r = ok(&mut s, full(json!({"op":"limited_dissolve","object":"g"})));
    assert_eq!(
        r["counts"],
        json!({"vertices":4,"edges":4,"faces":1}),
        "{r}"
    );
    let e = err(
        &mut s,
        json!({"op":"limited_dissolve","object":"g","angle_deg":200}),
    );
    assert_eq!(e["field"], "angle_deg");
    ok(&mut s, json!({"op":"undo","steps":2}));
    assert_eq!(query(&mut s, "g")["counts"]["faces"], 13);
}

#[test]
fn bridge_faces_and_fill_fan_through_commands() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c","size":2}),
    );
    ok(&mut s, json!({"op":"subdivide","object":"c","levels":2}));
    let before = query(&mut s, "c");
    // The centre 2 x 2 faces of the top and bottom: a tunnel along Y.
    ok(
        &mut s,
        json!({"op":"select","object":"c","select":{"in_box":{"min":[-0.4,-5,-0.4],"max":[0.4,5,0.4]}}}),
    );
    let r = ok(&mut s, full(json!({"op":"bridge","object":"c","cuts":1})));
    assert_eq!(r["selection"]["count"], 16, "{r}");
    let q = query(&mut s, "c");
    assert_eq!(q["closed"], true, "{q}");
    assert_eq!(q["validate"]["valid"], true, "{q}");
    assert_eq!(
        q["counts"]["faces"].as_u64().unwrap(),
        before["counts"]["faces"].as_u64().unwrap() - 8 + 16
    );
    // Undo puts the patches back.
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(query(&mut s, "c")["counts"], before["counts"]);
    // Errors name their fields.
    let e = err(
        &mut s,
        json!({"op":"bridge","object":"c","faces":[0],"loops":[0,1]}),
    );
    assert_eq!(e["field"], "faces");
    let e = err(&mut s, json!({"op":"bridge","object":"c","faces":[0]}));
    assert_eq!(e["field"], "faces", "{e}");
    assert!(e.to_string().contains("1 connected region"), "{e}");
    let e = err(&mut s, json!({"op":"bridge","object":"c","faces":[100000]}));
    assert_eq!(e["code"], "face_not_found", "{e}");
    ok(
        &mut s,
        json!({"op":"select","object":"c","select":{"none":true}}),
    );
    let e = err(&mut s, json!({"op":"bridge","object":"c"}));
    assert_eq!(e["field"], "loops");

    // Fan: an open tube closed with a centre vertex per end.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"t","capped":false,"segments":12}),
    );
    let r = ok(&mut s, full(json!({"op":"fill","object":"t","mode":"fan"})));
    assert_eq!(r["selection"]["count"], 24, "{r}");
    assert_eq!(r["new_vertices"].as_array().unwrap().len(), 2, "{r}");
    let q = query(&mut s, "t");
    assert_eq!(q["closed"], true, "{q}");
    assert_eq!(q["validate"]["valid"], true);
}

#[test]
fn fill_caps_each_rim_of_a_tube_within_its_budget_and_limits_triangulation() {
    // An uncapped tube: both rims get a cap (n-gon and triangles), closed.
    for (mode, caps) in [("ngon", 2u64), ("triangles", 2 * (24 - 2))] {
        let mut s = Session::new();
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"cylinder","name":"t","segments":24,"capped":false}),
        );
        // Budget: 24 faces + (48 loop vertices + 2 per loop) is allowed.
        ok(&mut s, json!({"op":"set_limits","max_faces":24 + 48 + 4}));
        let r = ok(&mut s, full(json!({"op":"fill","object":"t","mode":mode})));
        assert_eq!(r["selection"]["count"], caps, "{mode}: {r}");
        let q = query(&mut s, "t");
        assert_eq!(q["closed"], true, "{mode}: {q}");
        assert_eq!(q["validate"]["valid"], true, "{mode}: {q}");
        ok(&mut s, json!({"op":"undo"}));
        // One face fewer and the prediction is over the limit.
        ok(&mut s, json!({"op":"set_limits","max_faces":24 + 48 + 3}));
        let e = err(&mut s, json!({"op":"fill","object":"t","mode":mode}));
        assert_eq!(e["code"], "budget_exceeded", "{e}");
    }
    // Triangulating a loop over the limit is refused, naming mode; n-gon
    // and fan fills of the same loops are not.
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"t","segments":4096,"capped":false}),
    );
    let e = err(&mut s, json!({"op":"fill","object":"t","mode":"triangles"}));
    assert_eq!(e["field"], "mode", "{e}");
    assert!(e.to_string().contains("2048"), "{e}");
    let r = ok(&mut s, full(json!({"op":"fill","object":"t"})));
    assert_eq!(r["selection"]["count"], 2, "{r}");
}

#[test]
fn bisect_and_dissolve_carry_a_shape_key_and_keep_sharp_edges() {
    // A 4 x 4 grid (2 m, z = 0) with one key whose offsets are a linear
    // field (half the position: the copy scaled 1.5 about the origin), so
    // every vertex an op interpolates must still read 0.5 * position, and
    // two sharp edges on the bottom row: one the cut splits, one it misses.
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":4,"ny":4,"size_x":2,"size_y":2}),
    );
    ok(&mut s, json!({"op":"duplicate","object":"g","name":"t"}));
    ok(
        &mut s,
        json!({"op":"transform","object":"t","target":"object","scale":1.5,"pivot":"origin"}),
    );
    ok(
        &mut s,
        json!({"op":"shape_key_add","object":"g","name":"k","from_object":"t","value":1}),
    );
    let id = |s: &Session, p: [f32; 2]| -> u32 {
        let m = &s.object("g").unwrap().mesh;
        m.vertices()
            .find(|&v| {
                let q = m.position(v);
                (q[0] - p[0]).abs() < 1e-6 && (q[1] - p[1]).abs() < 1e-6
            })
            .unwrap_or_else(|| panic!("no vertex at {p:?}"))
            .index() as u32
    };
    let (a, b, c, d) = (
        id(&s, [-1.0, -1.0]),
        id(&s, [-0.5, -1.0]),
        id(&s, [0.0, -1.0]),
        id(&s, [0.5, -1.0]),
    );
    ok(
        &mut s,
        json!({"op":"mark_sharp","object":"g","edges":[[a,b],[c,d]]}),
    );
    let check = |s: &Session, what: &str, sharp: usize| {
        let m = &s.object("g").unwrap().mesh;
        m.validate().unwrap();
        let k = crate::shape_keys::offsets(m, "k").expect("the key's layer");
        assert_eq!(k.len(), m.vertex_slots(), "{what}: one offset per slot");
        for v in m.vertices() {
            let (p, o) = (m.position(v), k[v.index()]);
            for x in 0..3 {
                assert!(
                    (o[x] - 0.5 * p[x]).abs() < 1e-5,
                    "{what}: vertex {v:?} at {p:?} has {o:?}"
                );
            }
        }
        assert_eq!(m.num_sharp(), sharp, "{what}");
    };
    check(&s, "before", 2);
    // The cut at x = 0.25 splits c-d (both halves stay sharp) and adds a
    // vertex on every crossing edge.
    let r = ok(
        &mut s,
        json!({"op":"bisect","object":"g","point":[0.25,0,0],"normal":[1,0,0]}),
    );
    assert!(r["warnings"].as_array().is_none_or(|w| w.is_empty()), "{r}");
    check(&s, "bisect", 3);
    let half = |s: &Session, x0: f32, x1: f32| {
        let (u, w) = (id(s, [x0, -1.0]), id(s, [x1, -1.0]));
        let m = &s.object("g").unwrap().mesh;
        m.is_sharp(
            m.find_halfedge(VertId::new(u), VertId::new(w))
                .unwrap()
                .edge(),
        )
    };
    assert!(half(&s, 0.0, 0.25) && half(&s, 0.25, 0.5) && half(&s, -1.0, -0.5));
    // Dissolving an inner vertex merges its four faces; the sharp edges
    // are elsewhere and stay, the key stays aligned.
    let v = id(&s, [-0.5, -0.5]);
    let r = ok(&mut s, json!({"op":"dissolve","object":"g","vertices":[v]}));
    assert!(r["warnings"].as_array().is_none_or(|w| w.is_empty()), "{r}");
    check(&s, "dissolve", 3);
    // Bottom row: dissolving the vertex between the two sharp halves joins
    // them into one sharp edge (it has only those two edges once the cut
    // edge above it is dissolved).
    let (u, w) = (id(&s, [0.25, -1.0]), id(&s, [0.25, -0.5]));
    let r = ok(
        &mut s,
        json!({"op":"dissolve","object":"g","edges":[[u,w]]}),
    );
    assert!(r["warnings"].as_array().is_none_or(|w| w.is_empty()), "{r}");
    // The two sharp halves become one sharp edge: carried, no warning.
    let r = ok(&mut s, json!({"op":"dissolve","object":"g","vertices":[u]}));
    assert!(r["warnings"].as_array().is_none_or(|w| w.is_empty()), "{r}");
    check(&s, "joined", 2);
    assert!(half(&s, 0.0, 0.5));
}

#[test]
fn dissolving_the_corner_of_a_sharp_triangle_reports_its_two_creases() {
    // A triangulated 2 x 2 grid; one triangle at the centre vertex has all
    // three edges sharp. Dissolving the centre merges its fan: the third
    // side stays sharp, but the two creases through the centre are gone,
    // and that side is not their join (it was an edge already).
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":2,"ny":2,"size_x":2,"size_y":2}),
    );
    ok(&mut s, json!({"op":"triangulate","object":"g"}));
    let (mid, c, d) = {
        let m = &s.object("g").unwrap().mesh;
        let mid = m
            .vertices()
            .find(|&v| m.position(v)[0] == 0.0 && m.position(v)[1] == 0.0)
            .unwrap();
        let f = m
            .faces()
            .find(|&f| m.face_vertices(f).any(|v| v == mid))
            .unwrap();
        let o: Vec<VertId> = m.face_vertices(f).filter(|&v| v != mid).collect();
        assert_eq!(o.len(), 2, "a triangle");
        (mid.index() as u32, o[0].index() as u32, o[1].index() as u32)
    };
    ok(
        &mut s,
        json!({"op":"mark_sharp","object":"g","edges":[[mid,c],[mid,d],[c,d]]}),
    );
    let r = ok(
        &mut s,
        json!({"op":"dissolve","object":"g","vertices":[mid]}),
    );
    let w = r["warnings"].to_string();
    assert!(w.contains("dropped 2 of the 3 sharp edges"), "{r}");
    let m = &s.object("g").unwrap().mesh;
    assert_eq!(m.num_sharp(), 1);
    let e = m
        .find_halfedge(VertId::new(c), VertId::new(d))
        .unwrap()
        .edge();
    assert!(m.is_sharp(e));
}

/// The vertex of object `o` at `(x, y)`.
fn vert_at(s: &Session, o: &str, p: [f32; 2]) -> u32 {
    let m = &s.object(o).unwrap().mesh;
    m.vertices()
        .find(|&v| {
            let q = m.position(v);
            (q[0] - p[0]).abs() < 1e-6 && (q[1] - p[1]).abs() < 1e-6
        })
        .unwrap_or_else(|| panic!("no vertex at {p:?}"))
        .index() as u32
}

#[test]
fn dissolving_two_neighbouring_sharp_vertices_joins_their_chain() {
    // A 3 x 1 grid with its two inner edges dissolved: one face whose
    // bottom row a-m1-m2-b is a sharp chain through two two-edge vertices.
    // Dissolving m1 and m2 together leaves one sharp edge a-b (not an edge
    // before): the chain is carried, no warning.
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":3,"ny":1,"size_x":3,"size_y":1}),
    );
    let inner = |s: &Session, x: f32| [vert_at(s, "g", [x, -0.5]), vert_at(s, "g", [x, 0.5])];
    let e = [inner(&s, -0.5), inner(&s, 0.5)];
    ok(&mut s, json!({"op":"dissolve","object":"g","edges":e}));
    assert_eq!(s.object("g").unwrap().mesh.num_faces(), 1);
    let [a, m1, m2, b] = [-1.5, -0.5, 0.5, 1.5].map(|x| vert_at(&s, "g", [x, -0.5]));
    ok(
        &mut s,
        json!({"op":"mark_sharp","object":"g","edges":[[a,m1],[m1,m2],[m2,b]]}),
    );
    let r = ok(
        &mut s,
        json!({"op":"dissolve","object":"g","vertices":[m1,m2]}),
    );
    assert!(r["warnings"].as_array().is_none_or(|w| w.is_empty()), "{r}");
    let m = &s.object("g").unwrap().mesh;
    m.validate().unwrap();
    assert_eq!(m.num_sharp(), 1);
    let h = m
        .find_halfedge(VertId::new(a), VertId::new(b))
        .expect("a-b");
    assert!(m.is_sharp(h.edge()));
}

#[test]
fn dissolving_two_sharp_vertices_whose_chain_ends_share_an_edge_warns() {
    // A triangulated 3 x 2 grid; the sharp loop c-m1-m2-d-c runs through
    // the two inner vertices m1, m2 and along the bottom edge c-d.
    // Dissolving m1 and m2 merges every face: c-d stays sharp, but it was
    // an edge already, so it is not the chain's join: the three creases
    // through m1 and m2 are reported.
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":3,"ny":2,"size_x":3,"size_y":2}),
    );
    ok(&mut s, json!({"op":"triangulate","object":"g"}));
    let [c, d] = [-0.5, 0.5].map(|x| vert_at(&s, "g", [x, -1.0]));
    let [m1, m2] = [-0.5, 0.5].map(|x| vert_at(&s, "g", [x, 0.0]));
    ok(
        &mut s,
        json!({"op":"mark_sharp","object":"g","edges":[[c,m1],[m1,m2],[m2,d],[c,d]]}),
    );
    let r = ok(
        &mut s,
        json!({"op":"dissolve","object":"g","vertices":[m1,m2]}),
    );
    let w = r["warnings"].to_string();
    assert!(w.contains("dropped 3 of the 4 sharp edges"), "{r}");
    let m = &s.object("g").unwrap().mesh;
    m.validate().unwrap();
    assert_eq!(m.num_sharp(), 1);
    let h = m
        .find_halfedge(VertId::new(c), VertId::new(d))
        .expect("c-d");
    assert!(m.is_sharp(h.edge()));
}

#[test]
fn dissolving_a_sharp_chain_with_an_end_removed_or_a_branch_reports_it() {
    // An open sharp chain a-m1-m2 on the 8-gon's bottom row: dissolving m1
    // and m2 removes its end m2 too, so a-b is not its join (and is not
    // sharp: m2-b was not): both creases are reported.
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":3,"ny":1,"size_x":3,"size_y":1}),
    );
    let inner = |s: &Session, x: f32| [vert_at(s, "g", [x, -0.5]), vert_at(s, "g", [x, 0.5])];
    let e = [inner(&s, -0.5), inner(&s, 0.5)];
    ok(&mut s, json!({"op":"dissolve","object":"g","edges":e}));
    let [a, m1, m2] = [-1.5, -0.5, 0.5].map(|x| vert_at(&s, "g", [x, -0.5]));
    ok(
        &mut s,
        json!({"op":"mark_sharp","object":"g","edges":[[a,m1],[m1,m2]]}),
    );
    let r = ok(
        &mut s,
        json!({"op":"dissolve","object":"g","vertices":[m1,m2]}),
    );
    assert!(
        r["warnings"]
            .to_string()
            .contains("dropped 2 of the 2 sharp edges"),
        "{r}"
    );
    assert_eq!(s.object("g").unwrap().mesh.num_sharp(), 0);

    // A branch: the centre of a triangulated 2 x 2 grid with three sharp
    // edges. Dissolving it leaves no single join for three creases.
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":2,"ny":2,"size_x":2,"size_y":2}),
    );
    ok(&mut s, json!({"op":"triangulate","object":"g"}));
    let mid = vert_at(&s, "g", [0.0, 0.0]);
    let around: Vec<u32> = {
        let m = &s.object("g").unwrap().mesh;
        m.vertex_outgoing(VertId::new(mid))
            .map(|h| m.to_vertex(h).index() as u32)
            .take(3)
            .collect()
    };
    assert_eq!(around.len(), 3);
    let edges: Vec<[u32; 2]> = around.iter().map(|&w| [mid, w]).collect();
    ok(
        &mut s,
        json!({"op":"mark_sharp","object":"g","edges":edges}),
    );
    let r = ok(
        &mut s,
        json!({"op":"dissolve","object":"g","vertices":[mid]}),
    );
    assert!(
        r["warnings"]
            .to_string()
            .contains("dropped 3 of the 3 sharp edges"),
        "{r}"
    );
}

#[test]
fn a_long_sharp_chain_dissolved_in_falling_order_is_carried_quickly() {
    // One 20000-gon with every edge sharp; dissolving all but vertices
    // 0, 1, 2 leaves a triangle whose side 2-0 joins the 19998-edge chain.
    // The lost edges are fed in falling vertex order (the order that made
    // deep parent chains in a naive union-find): the chain still counts as
    // carried, and the bookkeeping stays linear.
    let n = 20_000u32;
    let p: Vec<[f32; 3]> = (0..n)
        .map(|i| {
            let t = std::f32::consts::TAU * i as f32 / n as f32;
            [t.cos(), t.sin(), 0.0]
        })
        .collect();
    let face: Vec<u32> = (0..n).collect();
    let mut m = Mesh::from_polygons(&p, &[face]).unwrap();
    let all: Vec<crate::EdgeId> = m.edges().collect();
    for e in all {
        m.set_sharp(e, true);
    }
    let mut snap = EditSnapshot::capture(&m);
    snap.sharp
        .sort_by_key(|&(a, b, _, _)| std::cmp::Reverse(a.max(b)));
    let gone: Vec<VertId> = (3..n).rev().map(VertId::new).collect();
    crate::ops::dissolve_verts(&mut m, &gone);
    m.validate().unwrap();
    assert_eq!(m.num_vertices(), 3);
    let t = std::time::Instant::now();
    let w = carry_sharp(
        "dissolve",
        &mut m,
        &snap.sharp,
        &snap.sharp_spans,
        &snap.slots.verts,
        None,
    );
    let took = t.elapsed();
    assert!(w.is_none(), "{w:?}");
    assert_eq!(m.num_sharp(), 3);
    assert!(took.as_secs_f64() < 5.0, "carry_sharp took {took:?}");

    // The same chain with its join not sharp (the triangle's side 2-0
    // cleared): every one of the chain's 19998 edges is reported.
    let e = m
        .find_halfedge(VertId::new(2), VertId::new(0))
        .unwrap()
        .edge();
    m.set_sharp(e, false);
    let w = carry_sharp(
        "dissolve",
        &mut m,
        &snap.sharp,
        &snap.sharp_spans,
        &snap.slots.verts,
        None,
    )
    .expect("a warning");
    assert!(w.contains("dropped 19998 of the 20000"), "{w}");
}

/// The tilted cut through a 20 x 10 torus that meets itself at vertex 63.
fn saddle_cut(inner: bool) -> Value {
    let n = crate::math::normalize([-0.21727008, 0.75950265, 0.09412519]);
    json!({"op":"bisect","object":"t","point":n.map(|x| x * 0.10348985),"normal":n,
        "clear_inner":inner,"clear_outer":!inner,"fill":true})
}

#[test]
fn bisect_through_a_saddle_keeps_uvs_seams_and_sharp_edges_without_warnings() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"torus","name":"t","radius":1.0,"minor_radius":0.4,"segments":20,"rings":10}),
    );
    // Smooth all over, so that only the marked edges are sharp.
    ok(&mut s, json!({"op":"shade_smooth","object":"t"}));
    let n = crate::math::normalize([-0.21727008, 0.75950265, 0.09412519]);
    let side = |p: Point3| crate::math::dot(p, n) - 0.10348985;
    let hub = VertId::new(63);
    let mut copies = 0;
    for inner in [true, false] {
        // The edges at the shared vertex that stay, sharp and seams.
        let (at, edges) = {
            let m = &s.object("t").unwrap().mesh;
            let keep = |v: &VertId| {
                (side(m.position(*v)) > 1e-4) == inner && side(m.position(*v)).abs() > 1e-4
            };
            let e: Vec<[u32; 2]> = m
                .vertex_outgoing(hub)
                .map(|h| m.to_vertex(h))
                .filter(keep)
                .map(|v| [63, v.raw()])
                .collect();
            (m.position(hub), e)
        };
        assert!(edges.len() >= 2, "{edges:?}");
        ok(
            &mut s,
            json!({"op":"mark_sharp","object":"t","edges":edges}),
        );
        ok(&mut s, json!({"op":"mark_seam","object":"t","edges":edges}));
        let r = ok(&mut s, full(saddle_cut(inner)));
        assert!(r["warnings"].as_array().is_none_or(|w| w.is_empty()), "{r}");
        let q = query(&mut s, "t");
        assert_eq!(q["closed"], true, "{q}");
        assert_eq!(q["validate"]["valid"], true, "{q}");
        let m = &s.object("t").unwrap().mesh;
        assert_eq!((m.num_sharp(), m.num_seams()), (edges.len(), edges.len()));
        let hubs: Vec<VertId> = m.vertices().filter(|&v| m.position(v) == at).collect();
        copies += hubs.len() - 1;
        // Every sharp edge still starts at the shared vertex or its copy.
        for e in m.sharp_edges() {
            let h = e.halfedge(0);
            assert!(hubs.contains(&m.from_vertex(h)) || hubs.contains(&m.to_vertex(h)));
        }
        // Kept faces keep their corners' UVs; the caps have UVs too.
        let crate::attr::AttrData::Vec2(uv) = m
            .attr(crate::attr::AttrDomain::Corner, crate::attr::UV0)
            .unwrap()
        else {
            panic!("a UV layer");
        };
        for &v in &hubs {
            for h in m.vertex_outgoing(v) {
                assert!(uv[h.index()].iter().all(|x| x.is_finite()));
            }
        }
        ok(&mut s, json!({"op":"undo","steps":3}));
    }
    assert_eq!(copies, 1);
}

#[test]
fn a_sharp_edge_lost_beside_a_copied_vertex_is_still_reported() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"torus","name":"t","radius":1.0,"minor_radius":0.4,"segments":20,"rings":10}),
    );
    // Smooth all over, so that only the marked edges are sharp.
    ok(&mut s, json!({"op":"shade_smooth","object":"t"}));
    let edges: Vec<[u32; 2]> = {
        let m = &s.object("t").unwrap().mesh;
        m.vertex_outgoing(VertId::new(63))
            .map(|h| [63, m.to_vertex(h).raw()])
            .collect()
    };
    ok(
        &mut s,
        json!({"op":"mark_sharp","object":"t","edges":edges}),
    );
    for inner in [true, false] {
        let r = ok(&mut s, saddle_cut(inner));
        let left = s.object("t").unwrap().mesh.num_sharp();
        assert!(left < 4, "one side goes");
        let gone = format!("dropped {} of the 4 sharp edges", 4 - left);
        assert!(r["warnings"].to_string().contains(&gone), "{left}: {r}");
        ok(&mut s, json!({"op":"undo"}));
    }
}

#[test]
fn bisect_says_why_a_cut_loop_stays_open() {
    let put = |s: &mut Session, outline: &[[f32; 2]]| {
        let n = outline.len() as u32;
        let mut p: Vec<[f32; 3]> = outline.iter().map(|q| [q[0], q[1], 0.0]).collect();
        p.extend(outline.iter().map(|q| [q[0], q[1], 1.0]));
        let mut f: Vec<Vec<u32>> = vec![(0..n).rev().collect(), (n..2 * n).collect()];
        f.extend((0..n).map(|i| vec![i, (i + 1) % n, (i + 1) % n + n, i + n]));
        ok(s, json!({"op":"create_primitive","kind":"cube","name":"t"}));
        s.obj_mut(0).mesh = Mesh::from_polygons(&p, &f).unwrap();
    };
    let cut = json!({"op":"bisect","object":"t","point":[0,0,0.5],"normal":[0,0,1],"clear_outer":true,"fill":true});
    // Crosses itself.
    let mut s = Session::new();
    let o: Vec<[f32; 2]> = (0..300)
        .map(|k| {
            let t = std::f32::consts::TAU * (k as f32 + 0.5) / 300.0;
            let r = 1.0 + 0.3 * t.sin();
            [r * t.sin(), -r * (2.0 * t).sin()]
        })
        .collect();
    put(&mut s, &o);
    let r = ok(&mut s, cut.clone());
    assert!(r["warnings"].to_string().contains("crosses itself"), "{r}");
    // Too long to check.
    let mut s = Session::new();
    ok(&mut s, json!({"op":"set_limits","max_faces":1_000_000}));
    let o: Vec<[f32; 2]> = (0..40_000)
        .map(|k| {
            let t = std::f32::consts::TAU * k as f32 / 40_000.0;
            let r = if k % 2 == 0 { 0.98 } else { 1.0 };
            [r * t.cos(), r * t.sin()]
        })
        .collect();
    put(&mut s, &o);
    let r = ok(&mut s, cut);
    assert!(
        r["warnings"].to_string().contains("to check for folds"),
        "{r}"
    );
    // Runs into a hole: the sheet's own border.
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"t","capped":false}),
    );
    let r = ok(
        &mut s,
        json!({"op":"bisect","object":"t","normal":[1,0,0],"clear_outer":true,"fill":true}),
    );
    assert!(r["warnings"].to_string().contains("run into a hole"), "{r}");
}
