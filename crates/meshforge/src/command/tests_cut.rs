//! `bisect` and `knife` through the command API.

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
fn knife_cuts_a_window_outline() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"w","nx":4,"ny":4,"size_x":4,"size_y":4}),
    );
    let before = query(&mut s, "w")["counts"]["faces"].as_u64().unwrap();
    let r = ok(
        &mut s,
        full(
            json!({"op":"knife","object":"w","points":[[-0.7,-0.7,1],[0.7,-0.7,1],[0.7,0.7,1],[-0.7,0.7,1]],"closed":true}),
        ),
    );
    assert!(r["warnings"].as_array().is_none_or(|w| w.is_empty()), "{r}");
    assert_eq!(r["new_vertices"].as_array().unwrap().len(), 8, "{r}");
    let q = query(&mut s, "w");
    assert_eq!(q["validate"]["valid"], true);
    assert!(q["counts"]["faces"].as_u64().unwrap() > before);
}

#[test]
fn knife_warnings_and_errors() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"w","nx":2,"ny":2,"size_x":2,"size_y":2}),
    );
    let r = ok(
        &mut s,
        json!({"op":"knife","object":"w","points":[[5,5,0],[6,6,0]]}),
    );
    assert!(r["warnings"].to_string().contains("nothing was cut"), "{r}");
    let r = ok(
        &mut s,
        json!({"op":"knife","object":"w","points":[[-2,0.3,0],[0.5,0.3,0]]}),
    );
    assert!(
        r["warnings"].to_string().contains("end inside a face"),
        "{r}"
    );
    let e = err(
        &mut s,
        json!({"op":"knife","object":"w","points":[[0,0,0]]}),
    );
    assert_eq!(e["field"], "points");
    let e = err(
        &mut s,
        json!({"op":"knife","object":"w","points":[[0,0,0],[1,0,0]],"closed":true}),
    );
    assert_eq!(e["field"], "points");
    let e = err(
        &mut s,
        json!({"op":"knife","object":"w","points":[[0,0,0],[1,0,0]],"direction":[0,0,0]}),
    );
    assert_eq!(e["field"], "direction");
    let e = err(
        &mut s,
        json!({"op":"knife","object":"w","points":[[0,0,0],[1e10,0,0]]}),
    );
    assert_eq!(e["field"], "points");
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
    let e = err(&mut s, json!({"op":"bridge","object":"b"}));
    assert_eq!(e["field"], "loops");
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
fn smooth_and_shrink_fatten_through_commands() {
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
    // query splits bent quads one way; smooth keeps the split-independent
    // volume, so the two agree only to the bend of these very noisy quads.
    assert!(((v1 - v0) / v0).abs() < 1e-2, "{v0} {v1}");
    ok(&mut s, json!({"op":"smooth","object":"p","repeat":10}));
    let v2 = query(&mut s, "p")["volume"].as_f64().unwrap();
    assert!(v2 < 0.99 * v0 && v2 < v1, "{v0} {v1} {v2}");
    // Errors.
    for (c, f) in [
        (json!({"op":"smooth","object":"p","factor":2}), "factor"),
        (json!({"op":"smooth","object":"p","repeat":0}), "repeat"),
        (json!({"op":"smooth","object":"p","axes":"xw"}), "axes"),
        (
            json!({"op":"smooth","object":"p","vertices":[]}),
            "vertices",
        ),
        (
            json!({"op":"smooth","object":"p","vertices":[0],"faces":[0]}),
            "faces",
        ),
        (
            json!({"op":"shrink_fatten","object":"p","distance":1e10}),
            "distance",
        ),
        (
            json!({"op":"shrink_fatten","object":"p","distance":1e9,"even":true}),
            "distance",
        ),
    ] {
        let e = err(&mut s, c.clone());
        assert_eq!(e["field"], f, "{c} {e}");
    }
    // Shrink/fatten a face's vertices only; undo puts them back.
    let before = query(&mut s, "p")["volume"].as_f64().unwrap();
    let r = ok(
        &mut s,
        full(json!({"op":"shrink_fatten","object":"p","distance":0.1})),
    );
    assert_eq!(r["moved_vertices"], 482);
    assert!(query(&mut s, "p")["volume"].as_f64().unwrap() > before * 1.2);
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(query(&mut s, "p")["volume"].as_f64().unwrap(), before);
    let r = ok(
        &mut s,
        full(json!({"op":"shrink_fatten","object":"p","faces":[0],"distance":-0.01,"even":true})),
    );
    assert_eq!(r["moved_vertices"], 3);
    // The selection is the default.
    ok(
        &mut s,
        json!({"op":"select","object":"p","select":{"faces":[100]}}),
    );
    let r = ok(&mut s, full(json!({"op":"smooth","object":"p","axes":"z"})));
    assert_eq!(r["moved_vertices"], 4);
}
