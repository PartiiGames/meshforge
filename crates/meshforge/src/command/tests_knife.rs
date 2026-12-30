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

/// A short line is held to the session's limit like any other.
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

/// All that a command may change in a session, positions bit for bit.
fn state(s: &Session) -> (Vec<std::sync::Arc<SessionObject>>, Vec<[u32; 3]>) {
    let at = (s.objects().iter()).flat_map(|o| o.mesh.positions());
    (
        s.objects().to_vec(),
        at.map(|p| p.map(f32::to_bits)).collect(),
    )
}

/// Cuts of a linked copy (turned, scaled and hung on a parent) and with a
/// linked cutter, in scene space: as on plain copies, and the link stays.
#[test]
fn knife_in_scene_space_on_linked_and_hung_objects() {
    let scene = |linked: bool| {
        let mut s = boxed();
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"cylinder","name":"c","radius":0.5,"height":9,"segments":12}),
        );
        ok(&mut s, json!({"op":"add_empty","name":"e"}));
        for (from, name, at, turn, scale) in [
            ("b", "b2", [9, 0, 0], [0, 30, 0], 2),
            ("c", "c2", [9, 0, 0], [0, 0, 0], 1),
        ] {
            ok(
                &mut s,
                json!({"op":"duplicate","object":from,"name":name,"linked":linked,
                    "translate":at,"rotate_deg":turn,"scale":[scale,scale,scale]}),
            );
        }
        ok(
            &mut s,
            json!({"op":"parent","objects":["b2","c2"],"to":"e"}),
        );
        ok(
            &mut s,
            json!({"op":"set_transform","object":"e","translate":[0,1,0]}),
        );
        s
    };
    let world = |s: &Session, name: &str| {
        let o = s.object(name).unwrap();
        o.world_mesh("test", u64::MAX).unwrap().into_owned()
    };
    // (The copy is 4 wide around [9, 1, 0], its top at 3.)
    let line = json!([[8.5, 3, 0], [9.5, 3, 0.1], [9, 3, 0.8]]);
    for (cmd, at) in [
        (
            json!({"op":"knife","object":"b2","points":line,"closed":true}),
            3,
        ),
        (
            json!({"op":"knife","object":"b2","points":line,"closed":true,"direction":[0,-1,0]}),
            3,
        ),
        (
            json!({"op":"knife_project","object":"b2","cutter":"c2","direction":[0,-1,0]}),
            12,
        ),
    ] {
        let (mut a, mut b) = (scene(true), scene(false));
        let (whole, other) = (state(&a), a.object("c").unwrap().mesh.clone());
        let r = ok(&mut a, cmd.clone());
        assert_eq!(r["edges"], at, "{cmd}: {r}");
        ok(&mut b, cmd.clone());
        let (x, y) = (world(&a, "b2"), world(&b, "b2"));
        x.validate().unwrap();
        assert_eq!(
            (x.num_faces(), x.num_vertices()),
            (y.num_faces(), y.num_vertices()),
            "{cmd}"
        );
        for v in x.vertices() {
            let (p, q) = (x.position(v), y.position(v));
            assert!((0..3).all(|k| (p[k] - q[k]).abs() < 1e-4), "{p:?} {q:?}");
        }
        // Every new vertex is on the top, 3 up.
        let up = x
            .vertices()
            .filter(|&v| (x.position(v)[1] - 3.0).abs() < 1e-4);
        assert_eq!(up.count(), 4 + at, "{cmd}");
        // The first copy was cut as well, the cutter not.
        assert_eq!(world(&a, "b").num_faces(), x.num_faces(), "{cmd}");
        assert_eq!(a.object("c").unwrap().mesh, other, "{cmd}");
        ok(&mut a, json!({"op":"undo"}));
        assert!(state(&a) == whole, "{cmd}: undo");
    }
}

/// Live modifiers stay and work on the cut mesh; tags and materials go over
/// to the parts.
#[test]
fn knife_under_modifiers_with_tags_and_materials() {
    let mut s = boxed();
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"b","modifier":{"type":"subdivide","levels":2}}),
    );
    let top = {
        let m = &s.objects()[0].mesh;
        let f = m.faces().find(|&f| m.face_centroid(f)[1] > 0.9).unwrap();
        f.index()
    };
    ok(
        &mut s,
        json!({"op":"tag","object":"b","name":"lid","faces":[top]}),
    );
    ok(
        &mut s,
        json!({"op":"set_material","object":"b","name":"red","faces":[top]}),
    );
    let line = json!([[-3, 0, 0.1], [3, 0, 0.1]]);
    let cmd = json!({"op":"knife","object":"b","points":line,"direction":[0,-1,0]});
    let was = state(&s);
    // The limit counts the cage, as for every edit under modifiers.
    ok(&mut s, json!({"op":"set_limits","max_faces":6}));
    let e = err(&mut s, cmd.clone(), "points");
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(e["estimated_faces"], 7, "{e}");
    assert!(state(&s) == was, "a refused cut changed the object");
    ok(&mut s, json!({"op":"set_limits","max_faces":1000}));
    ok(&mut s, cmd);
    let o = &s.objects()[0];
    // (Two halves on top, the bottom, and two sides with a corner more.)
    assert_eq!(o.mesh.num_faces(), 7);
    assert_eq!(o.evaluated().num_faces(), 4 * (2 * 4 + 4 + 2 * 4 + 2 * 5));
    let r = ok(
        &mut s,
        json!({"op":"select","object":"b","select":{"tag":"lid"}}),
    );
    assert_eq!(s.objects()[0].selection.ids.len(), 2, "{r}");
    let m = &s.objects()[0].mesh;
    let of = m
        .attr(crate::AttrDomain::Face, crate::attr::MATERIAL)
        .unwrap();
    let of = of.as_i32().unwrap();
    let red = |up: bool| {
        let fs = m.faces().filter(|&f| (m.face_centroid(f)[1] > 0.9) == up);
        fs.map(|f| of[f.index()])
            .collect::<std::collections::BTreeSet<_>>()
    };
    assert!(red(true).len() == 1 && red(true).is_disjoint(&red(false)));
}

/// A refusal by the cut itself, past the budget: nothing has changed. And
/// `from_json` reads the commands as serde does.
#[test]
fn knife_refusals_put_everything_back() {
    let mut s = boxed();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g"}),
    );
    ok(
        &mut s,
        json!({"op":"duplicate","object":"b","name":"b2","linked":true,"translate":[5,0,0]}),
    );
    ok(
        &mut s,
        json!({"op":"select","object":"b","select":{"faces":[1]}}),
    );
    let was = state(&s);
    for (cmd, field) in [
        (
            json!({"op":"knife_project","object":"b2","cutter":"g","direction":[1,0,0]}),
            "cutter",
        ),
        (
            json!({"op":"knife_project","object":"b2","cutter":"b2","direction":[1,0,0]}),
            "cutter",
        ),
        (
            json!({"op":"knife","object":"b2","points":[[0,0,0],[1,1,1]],"direction":[0,0,0]}),
            "direction",
        ),
    ] {
        let a = Command::from_json(&cmd).unwrap();
        let b: Command = serde_json::from_value(cmd.clone()).unwrap();
        assert_eq!(format!("{a:?}"), format!("{b:?}"));
        err(&mut s, cmd.clone(), field);
        assert!(state(&s) == was, "{cmd}");
    }
}

/// A stretch drawn there and back inside a face is left out, and said to be;
/// one no longer than the snapping distance is not worth a word.
#[test]
fn knife_says_what_it_leaves_out() {
    for (tip, said) in [(0.3, true), (1e-6, false)] {
        let mut s = Session::new();
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"cube","name":"b"}),
        );
        let r = ok(
            &mut s,
            json!({"op":"knife","object":"b","direction":[0,0,-1],"ends":"join",
                "points":[[-1,0,0],[0,0,0],[0,tip,0],[0,0,0],[1,0,0]]}),
        );
        let has = r["warnings"].to_string().contains("there and back");
        assert_eq!(has, said, "{tip}: {r}");
        assert_eq!(s.objects()[0].mesh.num_faces(), 7);
    }
}

/// A small mesh far away is cut coarsely: refusals say what helps, and moved
/// nearer the same cut is whole.
#[test]
fn knife_far_from_the_origin_says_what_helps() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"b","size":0.2}),
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"c","radius":0.003,"height":1,"segments":8}),
    );
    let there =
        |d: f64| json!({"op":"transform","object":"*","target":"object","translate":[d,0,0]});
    let cut = json!({"op":"knife_project","object":"b","cutter":"c","direction":[0,-1,0]});
    let go = |s: &mut Session, d: f64| {
        for o in ["b", "c"] {
            let mut c = there(d);
            c["object"] = json!(o);
            ok(s, c);
        }
    };
    go(&mut s, 30_000.0);
    let e = err(&mut s, cut.clone(), "cutter");
    assert!(
        e["hint"].as_str().unwrap().contains("move it nearer"),
        "{e}"
    );
    go(&mut s, -30_000.0);
    ok(&mut s, cut);
    assert!(s.objects()[0].mesh.num_faces() > 6);
    // The same refusal for a threshold that is too wide.
    ok(&mut s, json!({"op":"undo"}));
    let e = err(
        &mut s,
        json!({"op":"knife_project","object":"b","cutter":"c","direction":[0,-1,0],"threshold":0.02}),
        "cutter",
    );
    assert!(e["hint"].as_str().unwrap().contains("smaller one"), "{e}");
}

/// Every cut of a shape far from the origin for its size says so, whatever
/// else it does; near the origin none does, however large the threshold.
#[test]
fn knife_far_from_the_origin_always_warns() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"b","size":1}),
    );
    let mid = json!({"op":"knife","object":"b","points":[[-1,0.1,0],[1,0.2,0]],"direction":[0,0,-1],"through":true,"threshold":0.02});
    let r = ok(&mut s, mid);
    assert!(!warned(&r, "far from the scene's origin"), "{r}");
    ok(&mut s, json!({"op":"undo"}));
    ok(
        &mut s,
        json!({"op":"transform","object":"b","target":"object","translate":[30000,0,0]}),
    );
    for through in [json!(true), json!(false)] {
        let r = ok(
            &mut s,
            json!({"op":"knife","object":"b","points":[[29999,0.1,0],[30001,0.2,0]],"direction":[0,0,-1],"through":through}),
        );
        assert!(
            warned(&r, "up to about 0.096 units; move it to the origin"),
            "{r}"
        );
        ok(&mut s, json!({"op":"undo"}));
    }
    let r = ok(
        &mut s,
        json!({"op":"knife","object":"b","points":[[29999.8,0.1,0.5],[30000.2,0.2,0.5]],"ends":"extend"}),
    );
    assert!(
        warned(&r, "up to about 0.082 units; move it to the origin"),
        "{r}"
    );
}

/// A closed line that encloses nothing is refused with what to do.
#[test]
fn knife_round_nothing_is_refused() {
    let mut s = boxed();
    let was = state(&s);
    let e = err(
        &mut s,
        json!({"op":"knife","object":"b","points":[[-0.2,0.1,1],[0.2,0.1,1],[0,0.1,1]],"closed":true}),
        "points",
    );
    let hint = e["hint"].as_str().unwrap();
    assert!(hint.contains("leave out closed"), "{e}");
    assert!(was == state(&s));
}
