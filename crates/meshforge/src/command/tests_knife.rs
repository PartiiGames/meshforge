//! `knife` and `knife_project` through the command API.

use super::*;
use serde_json::Value;

fn run(s: &mut Session, mut cmd: Value) -> Value {
    cmd["reply"] = json!("full");
    serde_json::from_str(&s.apply_json(&cmd.to_string())).unwrap()
}

fn ok(s: &mut Session, cmd: Value) -> Value {
    let out = run(s, cmd.clone());
    assert_eq!(out["ok"], true, "command {cmd} failed: {out}");
    out["result"].clone()
}

fn err(s: &mut Session, cmd: Value, field: &str) -> Value {
    let before: Vec<Mesh> = s.objects().iter().map(|o| o.mesh.clone()).collect();
    let out = run(s, cmd.clone());
    assert_eq!(out["ok"], false, "command {cmd} should fail: {out}");
    assert_eq!(out["error"]["field"], field, "{cmd} {out}");
    let after: Vec<Mesh> = s.objects().iter().map(|o| o.mesh.clone()).collect();
    assert_eq!(before, after, "{cmd}");
    out["error"].clone()
}

fn warned(r: &Value, what: &str) -> bool {
    r["warnings"]
        .as_array()
        .is_some_and(|w| w.iter().any(|x| x.as_str().unwrap().contains(what)))
}

fn boxed() -> Session {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"b","size":2}),
    );
    s
}

#[test]
fn knife_over_the_surface() {
    let mut s = boxed();
    let before = s.objects()[0].mesh.clone();
    let tri = json!([[-0.2, 1, -0.2], [0.2, 1, -0.2], [0, 1, 0.2]]);
    let r = ok(
        &mut s,
        json!({"op":"knife","object":"b","points":tri,"closed":true}),
    );
    assert_eq!(r["edges"], 3, "{r}");
    let m = &s.objects()[0].mesh;
    m.validate().unwrap();
    assert_eq!(m.num_faces(), 8);
    // The triangle is selected: it can be extruded at once.
    assert_eq!(s.objects()[0].selection.ids.len(), 1);
    ok(&mut s, json!({"op":"extrude","object":"b","distance":0.5}));
    ok(&mut s, json!({"op":"undo"}));
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(s.objects()[0].mesh, before);
    let line = json!([[0, 1, 0.1], [1, 0, 0.1]]);
    let r = ok(&mut s, json!({"op":"knife","object":"b","points":line}));
    assert!(warned(&r, "trimmed"), "{r}");
    assert!(warned(&r, "no face was split"), "{r}");
    let r = ok(
        &mut s,
        json!({"op":"knife","object":"b","points":line,"ends":"extend"}),
    );
    assert!(r["warnings"].as_array().is_none_or(|w| w.is_empty()), "{r}");
    assert_eq!(s.objects()[0].mesh.num_faces(), 8);
}

#[test]
fn knife_project_from_a_view_and_a_cutter() {
    let mut s = boxed();
    let sq = json!([
        [-0.3, 9, -0.3],
        [0.3, 9, -0.3],
        [0.3, 9, 0.3],
        [-0.3, 9, 0.3]
    ]);
    let c = |through: bool| json!({"op":"knife","object":"b","points":sq,"closed":true,"direction":[0,-1,0],"through":through});
    ok(&mut s, c(false));
    assert_eq!(s.objects()[0].mesh.num_faces(), 8);
    ok(&mut s, json!({"op":"undo"}));
    ok(&mut s, c(true));
    assert_eq!(s.objects()[0].mesh.num_faces(), 10);
    assert_eq!(s.objects()[0].selection.ids.len(), 2);
    ok(&mut s, json!({"op":"undo"}));
    // A cylinder's silhouette from above: a round hole's outline.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"c","radius":0.5,"height":4,"segments":16}),
    );
    let r = ok(
        &mut s,
        json!({"op":"knife_project","object":"b","cutter":"c","direction":[0,-1,0],"through":true}),
    );
    assert_eq!(r["edges"], 32, "{r}");
    let m = &s.objects()[0].mesh;
    m.validate().unwrap();
    assert_eq!(m.num_faces(), 10);
    // The two discs can be bridged into a tunnel.
    ok(&mut s, json!({"op":"bridge","object":"b"}));
    assert_eq!(s.objects()[0].mesh.euler_characteristic(), 0);
}

#[test]
fn knife_refusals_and_budget() {
    let mut s = boxed();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g"}),
    );
    let l = json!([[0, 1, 0.1], [1, 0, 0.1]]);
    err(
        &mut s,
        json!({"op":"knife","object":"b","points":[[0,0,0]]}),
        "points",
    );
    err(
        &mut s,
        json!({"op":"knife","object":"b","points":l,"closed":true}),
        "points",
    );
    err(
        &mut s,
        json!({"op":"knife","object":"b","points":l,"through":true}),
        "through",
    );
    err(
        &mut s,
        json!({"op":"knife","object":"b","points":l,"direction":[0,0,0]}),
        "direction",
    );
    err(
        &mut s,
        json!({"op":"knife","object":"b","points":l,"threshold":-1}),
        "threshold",
    );
    err(
        &mut s,
        json!({"op":"knife","object":"b","points":[[0,2e9,0],[1,0,0]]}),
        "points",
    );
    err(
        &mut s,
        json!({"op":"knife_project","object":"b","cutter":"b","direction":[0,-1,0]}),
        "cutter",
    );
    err(
        &mut s,
        json!({"op":"knife_project","object":"b","cutter":"g","direction":[1,0,0]}),
        "cutter",
    );
    let r = ok(
        &mut s,
        json!({"op":"knife","object":"b","points":[[8,0,0],[9,0,0]],"direction":[0,-1,0]}),
    );
    assert!(warned(&r, "no face was split"), "{r}");
    // Both paths hold to the budget.
    ok(&mut s, json!({"op":"delete_object","object":"g"}));
    ok(&mut s, json!({"op":"set_limits","max_faces":7}));
    let ring = json!([[0, 1, 0.1], [1, 0, 0.1], [0, -1, 0.1], [-1, 0, 0.1]]);
    let e = err(
        &mut s,
        json!({"op":"knife","object":"b","points":ring,"closed":true}),
        "points",
    );
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    let e = err(
        &mut s,
        json!({"op":"knife","object":"b","points":[[-3,0,0.1],[3,0,0.1]],"direction":[0,-1,0],"through":true}),
        "points",
    );
    assert_eq!(e["code"], "budget_exceeded", "{e}");
}

/// Points of a star polygon {n/k} on the XY plane, where a grid primitive lies.
fn star(n: u64, k: u64) -> Value {
    (0..n)
        .map(|i| {
            let a = std::f64::consts::TAU * (i * k % n) as f64 / n as f64;
            json!([0.4 * a.cos(), 0.4 * a.sin(), 0.0])
        })
        .collect()
}

/// Lines that cross themselves far more often than the session may hold
/// faces are refused before the work, with the object untouched.
#[test]
fn self_crossing_lines_are_refused_early() {
    for direction in [Value::Null, json!([0, 0, -1])] {
        let mut s = Session::new();
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"grid","name":"g","nx":1,"ny":1}),
        );
        let mut c = json!({"op":"knife","object":"g","points":star(1001, 500),"closed":true});
        if !direction.is_null() {
            c["direction"] = direction;
        }
        let t = std::time::Instant::now();
        err(&mut s, c, "points");
        assert!(t.elapsed().as_secs() < 20, "{:?}", t.elapsed());
    }
}

/// A line too short to be predicted is held to the session's limit by what
/// it did, and undone.
#[test]
fn a_short_line_keeps_to_the_session_limit() {
    let mut s = Session::new();
    for name in ["g", "other"] {
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"grid","name":name,"nx":40,"ny":40}),
        );
    }
    let cut = json!({"op":"knife","object":"g","points":[[-0.9,-0.9,0],[0.9,0.87,0]]});
    // (Which way the grid lies does not matter: the points go to it.)
    ok(&mut s, json!({"op":"set_limits","max_total_faces":3210}));
    let e = err(&mut s, cut.clone(), "points");
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(e["limit_kind"], "total", "{e}");
    ok(&mut s, json!({"op":"set_limits","max_total_faces":4000}));
    ok(&mut s, cut);
    assert!(s.total_faces() > 3210);
}

/// The error names the field `knife_project` has.
#[test]
fn a_cutter_with_too_long_an_outline() {
    let mut s = boxed();
    // 22,000 separate triangles: 66,000 border edges.
    let pos: Vec<[f32; 3]> = (0..66_000)
        .map(|i| {
            [
                (i / 3) as f32 + (i % 3 == 1) as u8 as f32 * 0.5,
                (i % 3 == 2) as u8 as f32,
                0.0,
            ]
        })
        .collect();
    let fs: Vec<Vec<u32>> = (0..22_000)
        .map(|t| vec![3 * t, 3 * t + 1, 3 * t + 2])
        .collect();
    let m = Mesh::from_polygons(&pos, &fs).unwrap();
    s.insert_object(&mut Vec::new(), "g".into(), m, None);
    err(
        &mut s,
        json!({"op":"knife_project","object":"b","cutter":"g","direction":[0,0,-1]}),
        "cutter",
    );
}
