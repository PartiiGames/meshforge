//! Wave-2 edit commands (`smooth`, `separate`, `triangulate`,
//! `tris_to_quads`, `symmetrize`, `convex_hull`, `spin`, `screw`, and the
//! `ico_sphere` / `circle` primitives) through the command API.

use super::*;
use serde_json::Value;
use super::edit_b::MAX_SEPARATE_OBJECTS;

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
        json!({"op":"query","object":o,"include":["counts","volume","validate"],"reply":"full"}),
    )["query"]
        .clone()
}

fn counts(s: &mut Session, o: &str) -> (u64, u64) {
    let q = query(s, o);
    (
        q["counts"]["vertices"].as_u64().unwrap(),
        q["counts"]["faces"].as_u64().unwrap(),
    )
}

fn fields(s: &mut Session, cases: &[(Value, &str)]) {
    for (c, f) in cases {
        let e = err(s, c.clone());
        assert_eq!(e["field"], *f, "{c} {e}");
    }
}

#[test]
fn ico_sphere_and_circle_primitives() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"ico_sphere","name":"ico"}),
    );
    assert_eq!(counts(&mut s, "ico"), (42, 80));
    let q = query(&mut s, "ico");
    assert_eq!(q["closed"], true, "{q}");
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"ico_sphere","name":"i5","subdivisions":5,"radius":2}),
    );
    assert_eq!(counts(&mut s, "i5"), (2562, 5120));
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"circle","name":"c","segments":12}),
    );
    assert_eq!(counts(&mut s, "c"), (12, 1));
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"circle","name":"f","fill":"triangle_fan"}),
    );
    assert_eq!(counts(&mut s, "f"), (33, 32));
    fields(
        &mut s,
        &[
            (
                json!({"op":"create_primitive","kind":"ico_sphere","subdivisions":11}),
                "subdivisions",
            ),
            (
                json!({"op":"create_primitive","kind":"ico_sphere","segments":8}),
                "segments",
            ),
            (
                json!({"op":"create_primitive","kind":"circle","segments":2}),
                "segments",
            ),
            (
                json!({"op":"create_primitive","kind":"cube","fill":"ngon"}),
                "fill",
            ),
        ],
    );
    // The budget sees subdivisions.
    ok(&mut s, json!({"op":"set_limits","max_faces":10000}));
    let e = err(
        &mut s,
        json!({"op":"create_primitive","kind":"ico_sphere","subdivisions":8}),
    );
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(e["field"], "subdivisions", "{e}");
    assert_eq!(e["estimated_faces"], 20 * 4u64.pow(7));
}

#[test]
fn smooth_through_commands() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"p","segments":32,"rings":16}),
    );
    ok(
        &mut s,
        json!({"op":"displace","object":"p","noise":{"amplitude":0.05,"frequency":6,"seed":3}}),
    );
    let v0 = query(&mut s, "p")["volume"].as_f64().unwrap();
    let r = ok(
        &mut s,
        full(json!({"op":"smooth","object":"p","repeat":10,"preserve_volume":true})),
    );
    assert_eq!(r["moved_vertices"], 482, "{r}");
    assert!(r["warnings"].as_array().is_none_or(|w| w.is_empty()), "{r}");
    let v1 = query(&mut s, "p")["volume"].as_f64().unwrap();
    assert!(((v1 - v0) / v0).abs() < 1e-2, "{v0} {v1}");
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(query(&mut s, "p")["volume"].as_f64().unwrap(), v0);
    // Plain smoothing shrinks; Taubin hardly does.
    ok(&mut s, json!({"op":"smooth","object":"p","repeat":10}));
    let v2 = query(&mut s, "p")["volume"].as_f64().unwrap();
    ok(&mut s, json!({"op":"undo"}));
    ok(
        &mut s,
        json!({"op":"smooth","object":"p","repeat":10,"taubin":true}),
    );
    let v3 = query(&mut s, "p")["volume"].as_f64().unwrap();
    assert!(v2 < 0.99 * v0, "{v0} {v2}");
    assert!(((v3 - v0) / v0).abs() < 0.02 && v3 > v2, "{v0} {v2} {v3}");
    fields(
        &mut s,
        &[
            (json!({"op":"smooth","object":"p","factor":2}), "factor"),
            (json!({"op":"smooth","object":"p","repeat":0}), "repeat"),
            (json!({"op":"smooth","object":"p","axes":"xw"}), "axes"),
            (json!({"op":"smooth","object":"p","vertices":[]}), "vertices"),
            (
                json!({"op":"smooth","object":"p","vertices":[0],"faces":[0]}),
                "faces",
            ),
        ],
    );
    // The selection is the default; axes lock the others.
    ok(
        &mut s,
        json!({"op":"select","object":"p","select":{"faces":[100]}}),
    );
    let r = ok(&mut s, full(json!({"op":"smooth","object":"p","axes":"z"})));
    assert_eq!(r["moved_vertices"], 4);
}

#[test]
fn separate_selected_loose_and_material() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"a"}),
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"b","center":[3,0,0]}),
    );
    ok(
        &mut s,
        json!({"op":"join","objects":["a","b"],"name":"pair"}),
    );
    let r = ok(
        &mut s,
        json!({"op":"separate","object":"pair","by":"loose"}),
    );
    assert_eq!(r["created_objects"], json!(["pair.1"]), "{r}");
    assert_eq!(counts(&mut s, "pair"), (8, 6));
    assert_eq!(counts(&mut s, "pair.1"), (8, 6));
    assert_eq!(query(&mut s, "pair.1")["closed"], true);
    // Undo removes the new object and restores the joined one.
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(counts(&mut s, "pair"), (16, 12));
    let e = err(&mut s, json!({"op":"query","object":"pair.1"}));
    assert_eq!(e["code"], "unknown_object", "{e}");
    // Selected faces.
    let r = ok(
        &mut s,
        json!({"op":"separate","object":"pair","faces":[0,1],"name":"lid"}),
    );
    assert_eq!(r["created_objects"], json!(["lid"]), "{r}");
    assert_eq!(counts(&mut s, "pair").1, 10);
    assert_eq!(counts(&mut s, "lid").1, 2);
    // One connected part: a warning, nothing changes.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"a"}),
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"b","center":[0,3,0]}),
    );
    let r = ok(
        &mut s,
        full(json!({"op":"separate","object":"a","by":"loose"})),
    );
    assert!(r["warnings"].to_string().contains("one connected part"), "{r}");
    // By material.
    ok(
        &mut s,
        json!({"op":"set_material","object":"a","faces":[0,1],"name":"red","color":[1,0,0]}),
    );
    let r = ok(
        &mut s,
        json!({"op":"separate","object":"a","by":"material"}),
    );
    assert_eq!(r["created_objects"].as_array().unwrap().len(), 1, "{r}");
    fields(
        &mut s,
        &[
            (
                json!({"op":"separate","object":"b","by":"loose","faces":[0]}),
                "faces",
            ),
        ],
    );
    for c in [
        json!({"op":"separate","object":"b","faces":[99]}),
        json!({"op":"triangulate","object":"b","faces":[99]}),
        json!({"op":"spin","object":"b","faces":[99]}),
    ] {
        assert_eq!(err(&mut s, c)["code"], "face_not_found");
    }
    let e = err(&mut s, json!({"op":"separate","object":"b"}));
    assert_eq!(e["code"], "empty_selection", "{e}");
}

#[test]
fn triangulate_and_tris_to_quads_round_trip() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":4,"ny":4}),
    );
    let r = ok(&mut s, full(json!({"op":"triangulate","object":"g"})));
    assert_eq!(r["renumbered"], true, "{r}");
    assert_eq!(counts(&mut s, "g"), (25, 32));
    let r = ok(&mut s, full(json!({"op":"triangulate","object":"g"})));
    assert!(r["warnings"].to_string().contains("already"), "{r}");
    ok(&mut s, json!({"op":"tris_to_quads","object":"g"}));
    assert_eq!(counts(&mut s, "g"), (25, 16));
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(counts(&mut s, "g"), (25, 32));
    // A tight shape threshold keeps a skewed pair apart.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"c","segments":8}),
    );
    ok(
        &mut s,
        json!({"op":"triangulate","object":"c","faces":[8],"ngon_method":"clip"}),
    );
    assert_eq!(counts(&mut s, "c").1, 8 + 6 + 1);
    fields(
        &mut s,
        &[
            (
                json!({"op":"tris_to_quads","object":"g","face_threshold_deg":200}),
                "face_threshold_deg",
            ),
            (
                json!({"op":"tris_to_quads","object":"g","shape_threshold_deg":-1}),
                "shape_threshold_deg",
            ),
        ],
    );
    let e = err(
        &mut s,
        json!({"op":"triangulate","object":"g","quad_method":"best"}),
    );
    assert_eq!(e["code"], "parse", "{e}");
}

#[test]
fn symmetrize_makes_the_halves_match() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"b","size":[2,1,1],"center":[0.4,0,0]}),
    );
    let r = ok(&mut s, full(json!({"op":"symmetrize","object":"b"})));
    assert!(r["warnings"].as_array().is_none_or(|w| w.is_empty()), "{r}");
    let q = query(&mut s, "b");
    assert_eq!(q["closed"], true, "{q}");
    assert_eq!(q["validate"]["valid"], true, "{q}");
    // The negative half is 0.6 long: the result is 1.2 x 1 x 1.
    let v = q["volume"].as_f64().unwrap();
    assert!((v - 1.2).abs() < 1e-5, "{v}");
    ok(&mut s, json!({"op":"undo"}));
    ok(
        &mut s,
        json!({"op":"symmetrize","object":"b","keep":"positive"}),
    );
    let v = query(&mut s, "b")["volume"].as_f64().unwrap();
    assert!((v - 2.8).abs() < 1e-5, "{v}");
    // Nothing on the kept side.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"far","center":[5,0,0]}),
    );
    let e = err(&mut s, json!({"op":"symmetrize","object":"far"}));
    assert_eq!(e["field"], "keep", "{e}");
    assert_eq!(counts(&mut s, "far"), (8, 6));
    fields(
        &mut s,
        &[
            (
                json!({"op":"symmetrize","object":"b","merge_distance":-1}),
                "merge_distance",
            ),
            (
                json!({"op":"symmetrize","object":"b","offset":2e9}),
                "offset",
            ),
        ],
    );
}

#[test]
fn convex_hull_replaces_or_adds() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"p","segments":16,"rings":8}),
    );
    ok(
        &mut s,
        json!({"op":"displace","object":"p","noise":{"amplitude":0.1,"frequency":4,"seed":1}}),
    );
    let r = ok(
        &mut s,
        full(json!({"op":"convex_hull","object":"p","name":"hull","join_triangles":false})),
    );
    assert_eq!(r["created_objects"], json!(["hull"]), "{r}");
    // The summary is a result field, not a warning.
    assert!(r["warnings"].as_array().is_none_or(|w| w.is_empty()), "{r}");
    let q = query(&mut s, "hull");
    assert_eq!(q["closed"], true, "{q}");
    let (hv, hf) = counts(&mut s, "hull");
    assert_eq!(hf, 2 * hv - 4);
    assert_eq!(r["hull"]["object"], "hull", "{r}");
    assert_eq!(r["hull"]["hull_vertices"], hv, "{r}");
    assert_eq!(r["hull"]["triangles"], hf, "{r}");
    assert_eq!(r["hull"]["faces"], hf, "{r}");
    let total = r["hull"]["hull_vertices"].as_u64().unwrap()
        + r["hull"]["interior_points"].as_u64().unwrap();
    assert_eq!(total, counts(&mut s, "p").0, "{r}");
    // Brief replies keep it.
    let b = run(
        &mut s,
        json!({"op":"convex_hull","object":"p","name":"hull2","reply":"brief"}),
    );
    assert_eq!(b["result"]["hull"]["object"], "hull2", "{b}");
    ok(&mut s, json!({"op":"undo"}));
    let vp = query(&mut s, "p")["volume"].as_f64().unwrap();
    assert!(q["volume"].as_f64().unwrap() >= vp - 1e-6);
    // Replace the whole object; quads joined by default.
    ok(&mut s, json!({"op":"convex_hull","object":"p"}));
    let q = query(&mut s, "p");
    assert_eq!(q["closed"], true, "{q}");
    assert!(counts(&mut s, "p").1 <= hf);
    ok(&mut s, json!({"op":"undo"}));
    // Part of an object: the faces made only of chosen vertices are
    // replaced, the rest stays.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":4,"ny":4}),
    );
    ok(
        &mut s,
        json!({"op":"extrude","object":"g","faces":[0],"distance":0.5}),
    );
    let r = ok(
        &mut s,
        full(json!({"op":"convex_hull","object":"g","vertices":[0,1,5,6,25,26,27,28]})),
    );
    assert_eq!(r["renumbered"], true, "{r}");
    assert_eq!(query(&mut s, "g")["validate"]["valid"], true);
    ok(&mut s, json!({"op":"undo"}));
    // A cube's hull is the cube: 6 quads once joined.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c"}),
    );
    ok(&mut s, json!({"op":"convex_hull","object":"c"}));
    assert_eq!(counts(&mut s, "c"), (8, 6));
    // Flat or too few points.
    let e = err(
        &mut s,
        json!({"op":"convex_hull","object":"c","faces":[0]}),
    );
    assert_eq!(e["field"], "faces", "{e}");
    assert!(e["message"].to_string().contains("coplanar"), "{e}");
    let e = err(
        &mut s,
        json!({"op":"convex_hull","object":"c","vertices":[0,1]}),
    );
    assert_eq!(e["field"], "vertices", "{e}");
    let e = err(
        &mut s,
        json!({"op":"convex_hull","object":"c","name":"p"}),
    );
    assert_eq!(e["code"], "object_exists", "{e}");
}

#[test]
fn spin_and_screw_through_commands() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","center":[1.5,0,0]}),
    );
    let r = ok(
        &mut s,
        full(json!({"op":"spin","object":"g","steps":8})),
    );
    assert!(r["warnings"].as_array().is_none_or(|w| w.is_empty()), "{r}");
    let q = query(&mut s, "g");
    assert_eq!(q["closed"], true, "{q}");
    assert_eq!(q["validate"]["valid"], true, "{q}");
    assert_eq!(counts(&mut s, "g"), (32, 32));
    assert!(q["volume"].as_f64().unwrap() > 8.0, "{q}");
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(counts(&mut s, "g"), (4, 1));
    // Half a turn: capped both ends, the end cap selected.
    let r = ok(
        &mut s,
        full(json!({"op":"spin","object":"g","angle_deg":180,"steps":6})),
    );
    assert_eq!(r["selection"]["count"], 1, "{r}");
    assert_eq!(query(&mut s, "g")["closed"], true);
    ok(&mut s, json!({"op":"undo"}));
    // A profile touching the axis: a warning about the welded vertices.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"h","center":[0.5,0,0]}),
    );
    let r = ok(&mut s, full(json!({"op":"spin","object":"h","steps":8})));
    assert!(r["warnings"].to_string().contains("on the axis"), "{r}");
    assert_eq!(query(&mut s, "h")["closed"], true);
    // Screw: a spring of 3 turns.
    ok(
        &mut s,
        json!({"op":"screw","object":"g","offset":2,"turns":3,"steps":8}),
    );
    let q = query(&mut s, "g");
    assert_eq!(q["closed"], true, "{q}");
    assert_eq!(counts(&mut s, "g"), (4 * 25, 4 * 24 + 2));
    fields(
        &mut s,
        &[
            (json!({"op":"spin","object":"h","angle_deg":0}), "angle_deg"),
            (json!({"op":"spin","object":"h","steps":0}), "steps"),
            (json!({"op":"spin","object":"h","axis":[0,0,0]}), "axis"),
            (
                json!({"op":"screw","object":"h","offset":1,"turns":100,"steps":100}),
                "steps",
            ),
            (
                json!({"op":"screw","object":"h","offset":1,"turns":0}),
                "turns",
            ),
            (
                json!({"op":"screw","object":"h","offset":1e10}),
                "offset",
            ),
        ],
    );
    // A closed shell has no border to sweep.
    let e = err(&mut s, json!({"op":"spin","object":"h"}));
    assert_eq!(e["field"], "faces", "{e}");
    // The budget sees steps.
    ok(&mut s, json!({"op":"set_limits","max_faces":1000}));
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"k","nx":8,"ny":8,"center":[2,0,0]}),
    );
    let e = err(
        &mut s,
        json!({"op":"spin","object":"k","steps":4000}),
    );
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(e["field"], "steps", "{e}");
}

/// `k` disjoint triangles in a row: `k` loose parts.
fn triangles(k: usize) -> Mesh {
    let mut pos = Vec::with_capacity(3 * k);
    let mut polys = Vec::with_capacity(k);
    for i in 0..k {
        let x = i as f32 * 2.0;
        let b = pos.len() as u32;
        pos.extend([[x, 0.0, 0.0], [x + 1.0, 0.0, 0.0], [x, 1.0, 0.0]]);
        polys.push(vec![b, b + 1, b + 2]);
    }
    Mesh::from_polygons(&pos, &polys).unwrap()
}

fn session_with(name: &str, m: Mesh) -> Session {
    let mut s = Session::new();
    let mut tx = Vec::new();
    s.insert_new_object(&mut tx, name.into(), m, None);
    s
}

#[test]
fn separate_many_loose_parts_scales_linearly() {
    // Names skip ones already taken, in one pass.
    let mut s = session_with("m", triangles(5));
    let mut tx = Vec::new();
    s.insert_new_object(&mut tx, "m.2".into(), triangles(1), None);
    let r = ok(&mut s, full(json!({"op":"separate","object":"m","by":"loose"})));
    assert_eq!(r["created_objects"], json!(["m.1", "m.3", "m.4", "m.5"]));

    // Object-name work (objects scanned, names probed) grows linearly
    // with the part count: the old per-part name scan was cubic, and one
    // lookup per undo item quadratic.
    let steps = |k: usize| {
        let mut s = session_with("m", triangles(k));
        let before = name_steps();
        let r = ok(&mut s, json!({"op":"separate","object":"m","by":"loose"}));
        let n = name_steps() - before;
        assert_eq!(s.objects.len(), k, "{r}");
        assert_eq!(s.objects[k - 1].name, format!("m.{}", k - 1));
        n
    };
    let (s1, s4) = (steps(1000), steps(4000));
    assert!(s4 <= 3 * 4000, "4000 parts: {s4} name steps");
    assert!(s4 <= 4 * s1 + 64, "1000 parts {s1}, 4000 parts {s4} name steps");

    // Above the cap: refused before anything runs.
    let k = MAX_SEPARATE_OBJECTS as usize + 2;
    let mut s = session_with("m", triangles(k));
    let e = err(&mut s, json!({"op":"separate","object":"m","by":"loose"}));
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(e["limit_kind"], "objects", "{e}");
    assert_eq!(e["field"], "by", "{e}");
    assert_eq!(e["estimated_faces"], k as u64 - 1, "{e}");
    assert_eq!(s.objects.len(), 1);
    assert_eq!(s.objects[0].mesh.num_faces(), k);
}

#[test]
fn triangulate_big_ngons_fan_or_refuse() {
    let ngon = |m: usize, inner: f64| {
        let pts: Vec<[f32; 3]> = (0..m)
            .map(|i| {
                let t = i as f64 / m as f64 * std::f64::consts::TAU;
                let r = if i % 2 == 0 { 1.0 } else { inner };
                [(r * t.cos()) as f32, 0.0, (-r * t.sin()) as f32]
            })
            .collect();
        let poly: Vec<u32> = (0..m as u32).collect();
        Mesh::from_polygons(&pts, &[poly]).unwrap()
    };
    // 50k-corner convex disc: a fan, runs.
    let mut s = session_with("d", ngon(50_000, 1.0));
    ok(&mut s, json!({"op":"triangulate","object":"d"}));
    assert_eq!(s.objects[0].mesh.num_faces(), 49_998);
    // 50k-corner star: clipping would be quadratic, refused up front.
    let mut s = session_with("st", ngon(50_000, 0.9));
    let e = err(&mut s, json!({"op":"triangulate","object":"st","ngon_method":"clip"}));
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(e["limit_kind"], "triangulate_work", "{e}");
    let hint = e["hint"].as_str().unwrap();
    assert!(hint.contains("bisect") && !hint.contains("knife"), "{hint}");
    assert_eq!(e["field"], "faces", "{e}");
    assert_eq!(s.objects[0].mesh.num_faces(), 1);
    // A small star still triangulates.
    let mut s = session_with("st", ngon(200, 0.9));
    ok(&mut s, json!({"op":"triangulate","object":"st"}));
    assert_eq!(s.objects[0].mesh.num_faces(), 198);
}

/// Triangles folded over others are said, however the outline is split.
#[test]
fn triangulate_warns_of_folded_faces() {
    let face = |p: &[[f32; 2]]| {
        let pos: Vec<[f32; 3]> = p.iter().map(|q| [q[0], q[1], 0.0]).collect();
        Mesh::from_polygons(&pos, &[(0..p.len() as u32).collect::<Vec<_>>()]).unwrap()
    };
    // Winds round some of its inside twice.
    let twice = [
        [5.0, 0.0],
        [7.0, 5.0],
        [1.0, 1.0],
        [8.0, 3.0],
        [5.0, 9.0],
        [5.0, 1.0],
    ];
    // Two parts that meet at a corner.
    let touching = [
        [0.0, 0.0],
        [2.0, 0.0],
        [0.0, 2.0],
        [2.0, 4.0],
        [0.0, 4.0],
        [0.0, 2.0],
    ];
    for method in ["beauty", "clip"] {
        for (p, folds) in [(&twice, true), (&touching, false)] {
            let mut s = session_with("f", face(p));
            let r = ok(
                &mut s,
                json!({"op":"triangulate","object":"f","ngon_method":method}),
            );
            let said = r["warnings"]
                .to_string()
                .contains("1 faces have triangles that lie folded");
            assert_eq!(said, folds, "{method}: {r}");
        }
    }
}
