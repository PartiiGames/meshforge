//! Tests for `place`, `ground`, `distribute` and `clearance`: the prop
//! examples (lid on a crate, roof on a house, chair legs on the ground, a
//! sword guard against the blade) and analytic cases (box on box, sphere to
//! sphere distance and overlap, box inside box).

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

fn bbox(s: &mut Session, o: &str) -> ([f64; 3], [f64; 3]) {
    let r = ok(s, json!({"op":"query","object":o,"include":["bbox"]}));
    let b = &r["query"]["bbox"];
    let v = |k: &str| -> [f64; 3] {
        let a = b[k].as_array().unwrap();
        [0, 1, 2].map(|i| a[i].as_f64().unwrap())
    };
    (v("min"), v("max"))
}

fn near(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

#[track_caller]
fn assert_near(a: f64, b: f64, tol: f64) {
    assert!(near(a, b, tol), "{a} != {b} (tol {tol})");
}

/// A box of `size` centred at `c`.
fn boxed(s: &mut Session, name: &str, size: [f32; 3], c: [f32; 3]) {
    ok(
        s,
        json!({"op":"create_primitive","kind":"cube","name":name,"center":c}),
    );
    ok(
        s,
        json!({"op":"transform","object":name,"target":"object","scale":size,"pivot":"bbox_center"}),
    );
}

fn clearance(s: &mut Session, a: &str, b: &str) -> Value {
    ok(s, json!({"op":"clearance","object":a,"with":b}))["clearance"].clone()
}

#[test]
fn lid_on_crate_rests_on_top_and_centres() {
    let mut s = Session::new();
    boxed(&mut s, "crate", [1.0, 0.8, 1.0], [0.0, 0.4, 0.0]);
    boxed(&mut s, "lid", [1.1, 0.1, 1.1], [3.0, -2.0, 1.5]);
    let r = ok(
        &mut s,
        json!({"op":"place","object":"lid","target":"crate","mode":"on"}),
    );
    let t = &r["placement"]["moved"]["lid"];
    assert_near(t[0].as_f64().unwrap(), -3.0, 1e-5);
    assert_near(t[2].as_f64().unwrap(), -1.5, 1e-5);
    assert!(r["placement"]["contact"].is_array());
    assert_eq!(r["changed_objects"], json!(["lid"]));
    let (lo, hi) = bbox(&mut s, "lid");
    assert_near(lo[1], 0.8, 1e-5);
    assert_near(hi[1], 0.9, 1e-5);
    assert_near(lo[0] + hi[0], 0.0, 1e-5);
    let c = clearance(&mut s, "lid", "crate");
    assert_eq!(c["touching"], true, "{c}");
    assert_eq!(c["overlap"], false);
    assert_eq!(c["distance"], 0.0);
    // Undo puts it back.
    ok(&mut s, json!({"op":"undo"}));
    let (lo, _) = bbox(&mut s, "lid");
    assert_near(lo[1], -2.05, 1e-5);
}

#[test]
fn on_uses_the_real_surface_not_the_box() {
    // An L: a low slab with a tall post at +x. A crate placed over the slab
    // rests on the slab (y 0.2), not on the post's top (the box top, y 2).
    let mut s = Session::new();
    boxed(&mut s, "slab", [3.0, 0.2, 1.0], [0.0, 0.1, 0.0]);
    boxed(&mut s, "post", [0.2, 2.0, 0.2], [1.4, 1.0, 0.0]);
    ok(
        &mut s,
        json!({"op":"join","objects":["slab","post"],"name":"shelf"}),
    );
    boxed(&mut s, "box", [0.4, 0.4, 0.4], [0.0, 5.0, 0.0]);
    ok(
        &mut s,
        json!({"op":"place","object":"box","target":"shelf","mode":"on","at":[-0.5,0.2]}),
    );
    let (lo, hi) = bbox(&mut s, "box");
    assert_near(lo[1], 0.2, 1e-5);
    assert_near((lo[0] + hi[0]) / 2.0, -0.5, 1e-5);
    assert_near((lo[2] + hi[2]) / 2.0, 0.2, 1e-5);
    // The bbox option uses the box top.
    ok(
        &mut s,
        json!({"op":"place","object":"box","target":"shelf","mode":"on","at":[-0.5,0.2],"surface":"bbox","gap":0.1}),
    );
    let (lo, _) = bbox(&mut s, "box");
    assert_near(lo[1], 2.1, 1e-5);
    // Overlapping the post: the box straddles it and stops on its top.
    ok(
        &mut s,
        json!({"op":"place","object":"box","target":"shelf","mode":"on","at":[1.4,0.0]}),
    );
    let (lo, _) = bbox(&mut s, "box");
    assert_near(lo[1], 2.0, 1e-5);
}

#[test]
fn on_a_torus_rests_on_the_tube_and_misses_the_hole() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"torus","name":"ring","radius":0.5,"minor_radius":0.15,"segments":24,"rings":12}),
    );
    boxed(&mut s, "bead", [0.1, 0.1, 0.1], [0.0, 3.0, 0.0]);
    let e = err(
        &mut s,
        json!({"op":"place","object":"bead","target":"ring","mode":"on"}),
    );
    assert_eq!(e["code"], "invalid_argument");
    assert_eq!(e["field"], "center");
    let msg = e["message"].as_str().unwrap();
    assert!(msg.contains("never touches"), "{msg}");
    assert!(msg.contains("bbox"), "{msg}");
    // Nothing moved.
    let (lo, _) = bbox(&mut s, "bead");
    assert_near(lo[1], 2.95, 1e-5);
    ok(
        &mut s,
        json!({"op":"place","object":"bead","target":"ring","mode":"on","at":[0.5,0.0]}),
    );
    let (lo, _) = bbox(&mut s, "bead");
    // The tube's top ring of vertices is at y = 0.15 (rings at 30 degrees).
    assert_near(lo[1], 0.15, 1e-4);
}

#[test]
fn roof_on_house() {
    let mut s = Session::new();
    boxed(&mut s, "house", [2.0, 1.5, 2.0], [0.0, 0.75, 0.0]);
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cone","name":"roof","radius":1.6,"height":1.0,"segments":4}),
    );
    ok(
        &mut s,
        json!({"op":"transform","object":"roof","target":"object","rotate_deg":[0,45,0]}),
    );
    ok(
        &mut s,
        json!({"op":"place","object":"roof","target":"house","mode":"on"}),
    );
    let (lo, hi) = bbox(&mut s, "roof");
    assert_near(lo[1], 1.5, 1e-5);
    assert_near(hi[1], 2.5, 1e-5);
    assert_near(lo[0] + hi[0], 0.0, 1e-5);
    assert_eq!(clearance(&mut s, "roof", "house")["touching"], true);
}

#[test]
fn chair_legs_touch_the_ground() {
    let mut s = Session::new();
    boxed(&mut s, "seat", [1.0, 0.1, 1.0], [0.0, 2.0, 0.0]);
    let corners = [[-0.4, -0.4], [0.4, -0.4], [-0.4, 0.4], [0.4, 0.4]];
    let mut legs = Vec::new();
    for (i, c) in corners.iter().enumerate() {
        let n = format!("leg{i}");
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"cylinder","name":n,"radius":0.05,"height":0.9,"segments":8,"center":[c[0],-1.0 - i as f32,c[1]]}),
        );
        // Under the seat, at its own x/z.
        ok(
            &mut s,
            json!({"op":"place","object":n,"target":"seat","mode":"against","side":"-y","center":false}),
        );
        let (_, hi) = bbox(&mut s, &n);
        assert_near(hi[1], 1.95, 1e-5);
        legs.push(n);
    }
    let r = ok(
        &mut s,
        json!({"op":"ground","object":"seat","group":legs}),
    );
    assert_eq!(r["placement"]["moved"].as_object().unwrap().len(), 5);
    for n in &legs {
        let (lo, _) = bbox(&mut s, n);
        assert_near(lo[1], 0.0, 1e-5);
        assert_eq!(clearance(&mut s, n, "seat")["touching"], true);
    }
    let (lo, _) = bbox(&mut s, "seat");
    assert_near(lo[1], 0.9, 1e-5);
    // Grounding again changes nothing and says so.
    let r = ok(&mut s, json!({"op":"ground","object":"seat","group":legs}));
    assert!(r["warnings"][0].as_str().unwrap().contains("nothing moved"));
    let e = err(&mut s, json!({"op":"ground","object":"seat","group":["leg0","leg0"]}));
    assert_eq!(e["field"], "group");
}

#[test]
fn sword_guard_against_the_blade() {
    let mut s = Session::new();
    boxed(&mut s, "blade", [0.08, 1.0, 0.02], [0.0, 0.7, 0.0]);
    boxed(&mut s, "guard", [0.4, 0.05, 0.08], [1.0, 0.0, 0.5]);
    ok(
        &mut s,
        json!({"op":"place","object":"guard","target":"blade","mode":"against","side":"-y"}),
    );
    let (lo, hi) = bbox(&mut s, "guard");
    assert_near(hi[1], 0.2, 1e-5);
    assert_near(lo[0] + hi[0], 0.0, 1e-5);
    assert_near(lo[2] + hi[2], 0.0, 1e-5);
    assert_eq!(clearance(&mut s, "guard", "blade")["touching"], true);
    // A gap and the +x side.
    ok(
        &mut s,
        json!({"op":"place","object":"guard","target":"blade","mode":"against","side":"+x","gap":0.05}),
    );
    let (lo, _) = bbox(&mut s, "guard");
    assert_near(lo[0], 0.09, 1e-5);
    let c = clearance(&mut s, "guard", "blade");
    assert_near(c["distance"].as_f64().unwrap(), 0.05, 1e-5);
}

#[test]
fn inside_align_and_offset() {
    let mut s = Session::new();
    boxed(&mut s, "shelf", [2.0, 1.0, 0.5], [1.0, 2.0, 3.0]);
    boxed(&mut s, "book", [0.2, 0.3, 0.2], [-5.0, 0.0, 0.0]);
    ok(
        &mut s,
        json!({"op":"place","object":"book","target":"shelf","mode":"inside","offset":[0,0.1,0]}),
    );
    let (lo, hi) = bbox(&mut s, "book");
    assert_near((lo[0] + hi[0]) / 2.0, 1.0, 1e-5);
    assert_near((lo[1] + hi[1]) / 2.0, 2.1, 1e-5);
    assert_near((lo[2] + hi[2]) / 2.0, 3.0, 1e-5);
    ok(
        &mut s,
        json!({"op":"place","object":"book","target":"shelf","mode":"align","axes":"xy","anchor":"min"}),
    );
    let (lo, _) = bbox(&mut s, "book");
    assert_near(lo[0], 0.0, 1e-5);
    assert_near(lo[1], 1.5, 1e-5);
    let w = ok(
        &mut s,
        json!({"op":"place","object":"shelf","target":"book","mode":"inside"}),
    );
    assert!(w["warnings"][0].as_str().unwrap().contains("larger"));
}

#[test]
fn place_errors_say_what_to_do() {
    let mut s = Session::new();
    boxed(&mut s, "a", [1.0, 1.0, 1.0], [0.0, 0.0, 0.0]);
    boxed(&mut s, "b", [1.0, 1.0, 1.0], [3.0, 0.0, 0.0]);
    let e = err(&mut s, json!({"op":"place","object":"a","target":"b","mode":"against"}));
    assert_eq!(e["field"], "side");
    assert!(e["message"].as_str().unwrap().contains("-y"));
    let e = err(
        &mut s,
        json!({"op":"place","object":"a","target":"b","mode":"against","side":"+x","at":[0,0]}),
    );
    assert_eq!(e["field"], "at");
    let e = err(
        &mut s,
        json!({"op":"place","object":"a","target":"b","mode":"on","side":"+x"}),
    );
    assert!(e["message"].as_str().unwrap().contains("mode against"));
    let e = err(&mut s, json!({"op":"place","object":"a","target":"a","mode":"on"}));
    assert_eq!(e["field"], "target");
    let e = err(&mut s, json!({"op":"place","object":"a","target":"b","mode":"align"}));
    assert_eq!(e["field"], "axes");
    let e = err(
        &mut s,
        json!({"op":"place","object":"a","target":"b","mode":"align","axes":"xx"}),
    );
    assert_eq!(e["field"], "axes");
    let e = err(&mut s, json!({"op":"place","object":"a","target":"b","mode":"sideways"}));
    assert_eq!(e["code"], "parse");
    let e = err(&mut s, json!({"op":"clearance","object":"a","with":"zz"}));
    assert_eq!(e["code"], "unknown_object");
}

#[test]
fn distribute_gap_step_between() {
    let mut s = Session::new();
    boxed(&mut s, "p0", [0.2, 1.0, 0.2], [0.0, 0.0, 0.0]);
    boxed(&mut s, "p1", [0.4, 1.0, 0.2], [5.0, 1.0, 0.0]);
    boxed(&mut s, "p2", [0.2, 1.0, 0.2], [-3.0, 0.0, 2.0]);
    ok(
        &mut s,
        json!({"op":"distribute","objects":["p0","p1","p2"],"axis":"x","gap":0.5}),
    );
    let (l1, h1) = bbox(&mut s, "p1");
    let (l2, _) = bbox(&mut s, "p2");
    assert_near(l1[0], 0.6, 1e-5);
    assert_near(l2[0], h1[0] + 0.5, 1e-5);
    assert_near(l1[1], 0.5, 1e-5); // other axes unchanged
    let (_, h2) = bbox(&mut s, "p2");
    assert_near(h2[2], 2.1, 1e-5);
    ok(
        &mut s,
        json!({"op":"distribute","objects":["p0","p1","p2"],"axis":"z","step":1.0}),
    );
    let (l2, h2) = bbox(&mut s, "p2");
    assert_near((l2[2] + h2[2]) / 2.0, 2.0, 1e-5);
    ok(
        &mut s,
        json!({"op":"distribute","objects":["p0","p1","p2"],"axis":"y","between":[1.0,3.0]}),
    );
    let (l1, h1) = bbox(&mut s, "p1");
    assert_near((l1[1] + h1[1]) / 2.0, 2.0, 1e-5);
    let e = err(
        &mut s,
        json!({"op":"distribute","objects":["p0","p1"],"axis":"x","gap":1,"step":2}),
    );
    assert_eq!(e["field"], "gap");
    let e = err(
        &mut s,
        json!({"op":"distribute","objects":["p0"],"axis":"x","gap":1}),
    );
    assert_eq!(e["field"], "objects");
}

#[test]
fn clearance_box_to_box_gap_touch_and_overlap() {
    let mut s = Session::new();
    boxed(&mut s, "a", [1.0, 1.0, 1.0], [0.0, 0.0, 0.0]);
    boxed(&mut s, "b", [1.0, 1.0, 1.0], [1.3, 0.2, 0.0]);
    let c = clearance(&mut s, "a", "b");
    assert_eq!(c["overlap"], false);
    assert_eq!(c["touching"], false);
    assert_near(c["distance"].as_f64().unwrap(), 0.3, 1e-6);
    assert_near(c["point_a"][0].as_f64().unwrap(), 0.5, 1e-6);
    assert_near(c["point_b"][0].as_f64().unwrap(), 0.8, 1e-6);
    // Box on box, overlapping by 0.1 in y.
    ok(
        &mut s,
        json!({"op":"transform","object":"b","target":"object","translate":[-1.3,0.7,0]}),
    );
    let c = clearance(&mut s, "b", "a");
    assert_eq!(c["overlap"], true, "{c}");
    assert_near(c["depth"].as_f64().unwrap(), 0.1, 1e-5);
    let sep = &c["separate_by"];
    assert_near(sep[0].as_f64().unwrap(), 0.0, 1e-5);
    assert_near(sep[1].as_f64().unwrap(), 0.1, 1e-5);
    // Applying separate_by makes them touch.
    ok(
        &mut s,
        json!({"op":"transform","object":"b","target":"object","translate":sep}),
    );
    let c = clearance(&mut s, "b", "a");
    assert_eq!(c["touching"], true, "{c}");
    assert_eq!(c["overlap"], false);
}

#[test]
fn clearance_box_inside_box() {
    let mut s = Session::new();
    boxed(&mut s, "big", [2.0, 2.0, 2.0], [0.0, 0.0, 0.0]);
    boxed(&mut s, "small", [0.2, 0.2, 0.2], [0.0, 0.0, 0.0]);
    let c = clearance(&mut s, "small", "big");
    assert_eq!(c["overlap"], true, "{c}");
    assert!(c.get("crossing_point").is_none());
    // Out through a face: 1 (half of big) + 0.1 (half of small).
    assert_near(c["depth"].as_f64().unwrap(), 1.1, 1e-5);
}

#[test]
fn clearance_sphere_to_sphere() {
    let mut s = Session::new();
    let sphere = |s: &mut Session, n: &str, c: [f32; 3]| {
        ok(
            s,
            json!({"op":"create_primitive","kind":"uv_sphere","name":n,"radius":0.5,"segments":64,"rings":32,"center":c}),
        );
    };
    // Pole to pole along y: vertices on the sphere, exact.
    sphere(&mut s, "a", [0.0, 0.0, 0.0]);
    sphere(&mut s, "b", [0.0, 2.0, 0.0]);
    let c = clearance(&mut s, "a", "b");
    assert_near(c["distance"].as_f64().unwrap(), 1.0, 1e-5);
    assert_near(c["point_a"][1].as_f64().unwrap(), 0.5, 1e-5);
    assert_near(c["point_b"][1].as_f64().unwrap(), 1.5, 1e-5);
    // Along a skew direction: d - 2r, up to the facets' sagitta.
    ok(&mut s, json!({"op":"delete_object","object":"b"}));
    sphere(&mut s, "b", [1.2, 0.9, 0.7]);
    let d = (1.2f64 * 1.2 + 0.9 * 0.9 + 0.7 * 0.7).sqrt();
    let c = clearance(&mut s, "a", "b");
    let got = c["distance"].as_f64().unwrap();
    assert!(got >= d - 1.0 - 1e-5 && got <= d - 1.0 + 0.003, "{got} vs {}", d - 1.0);
    // Overlapping by 0.2 along y: depth 0.2 along the centre line.
    ok(&mut s, json!({"op":"delete_object","object":"b"}));
    sphere(&mut s, "b", [0.0, 0.8, 0.0]);
    let c = clearance(&mut s, "b", "a");
    assert_eq!(c["overlap"], true, "{c}");
    assert_near(c["depth"].as_f64().unwrap(), 0.2, 1e-4);
    assert_near(c["separate_by"][1].as_f64().unwrap(), 0.2, 1e-4);
}

#[test]
fn clearance_is_read_only() {
    let mut s = Session::new();
    boxed(&mut s, "a", [1.0, 1.0, 1.0], [0.0, 0.0, 0.0]);
    boxed(&mut s, "b", [1.0, 1.0, 1.0], [2.0, 0.0, 0.0]);
    let h = s.history().undo;
    let r = ok(&mut s, json!({"op":"clearance","object":"a","with":"b"}));
    assert_eq!(r["history"]["undo"], h);
    assert!(r.get("changed_objects").is_none());
}

fn section(s: &mut Session, o: &str, plane: Value) -> Value {
    ok(s, json!({"op":"section","object":o,"plane":plane}))["section"].clone()
}

#[test]
fn section_of_a_cube_is_its_square() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c","size":2}),
    );
    for (plane, area) in [
        (json!({"axis":"y","offset":0.3}), 4.0),
        (json!({"axis":"x","offset":-0.9}), 4.0),
        // Through two opposite edges: a 2 x 2.828 rectangle.
        (json!({"normal":[1,1,0]}), 4.0 * 2f64.sqrt()),
        // On the top face itself (vertices on the plane count as above it).
        (json!({"axis":"y","offset":1.0}), 4.0),
    ] {
        let r = section(&mut s, "c", plane.clone());
        assert_eq!(r["closed_count"], 1, "{plane}: {r}");
        assert_eq!(r["open_count"], 0);
        let p = &r["polylines"][0];
        assert_eq!(p["closed"], true);
        assert!(p.get("hole").is_none());
        assert_near(p["area"].as_f64().unwrap(), area, 1e-5);
        assert_near(r["area"].as_f64().unwrap(), area, 1e-5);
        assert_eq!(p["point_count"], 4, "{plane}: {p}");
    }
    let r = section(&mut s, "c", json!({"axis":"y","offset":0.3}));
    assert_near(r["polylines"][0]["length"].as_f64().unwrap(), 8.0, 1e-5);
    for p in r["polylines"][0]["points"].as_array().unwrap() {
        assert_near(p[1].as_f64().unwrap(), 0.3, 1e-6);
    }
    // A miss warns.
    let r = ok(
        &mut s,
        json!({"op":"section","object":"c","plane":{"axis":"y","offset":5}}),
    );
    assert_eq!(r["section"]["polylines"], json!([]));
    assert!(r["warnings"][0].as_str().unwrap().contains("misses"));
    // Bad planes.
    let e = err(
        &mut s,
        json!({"op":"section","object":"c","plane":{"axis":"y","normal":[0,1,0]}}),
    );
    assert_eq!(e["field"], "plane");
    let e = err(
        &mut s,
        json!({"op":"section","object":"c","plane":{"normal":[0,0,0]}}),
    );
    assert_eq!(e["field"], "plane.normal");
}

#[test]
fn section_of_a_tube_has_a_hole_and_an_open_sheet_is_open() {
    let mut s = Session::new();
    boxed(&mut s, "outer", [2.0, 1.0, 2.0], [0.0, 0.0, 0.0]);
    boxed(&mut s, "inner", [1.0, 2.0, 1.0], [0.0, 0.0, 0.0]);
    ok(
        &mut s,
        json!({"op":"boolean","object":"outer","with":"inner","mode":"difference"}),
    );
    let r = section(&mut s, "outer", json!({"axis":"y","offset":0.1}));
    assert_eq!(r["closed_count"], 2, "{r}");
    let p = r["polylines"].as_array().unwrap();
    assert_eq!(p[0]["hole"].as_bool().unwrap_or(false), false);
    assert_eq!(p[1]["hole"], true);
    assert_near(p[0]["area"].as_f64().unwrap(), 4.0, 1e-5);
    assert_near(p[1]["area"].as_f64().unwrap(), 1.0, 1e-5);
    assert_near(r["area"].as_f64().unwrap(), 3.0, 1e-5);
    // A grid (open sheet) in XY cut by x = 0.1: one open line.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":4,"ny":4}),
    );
    let r = section(&mut s, "g", json!({"axis":"x","offset":0.1}));
    assert_eq!(r["open_count"], 1, "{r}");
    let p = &r["polylines"][0];
    assert_eq!(p["closed"], false);
    assert!(p.get("area").is_none());
    assert_near(p["length"].as_f64().unwrap(), 1.0, 1e-5);
    // Thinning keeps the measures.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","radius":1,"segments":64,"rings":32}),
    );
    let r = ok(
        &mut s,
        json!({"op":"section","object":"ball","plane":{"axis":"y"},"max_points":16}),
    )["section"]
        .clone();
    let p = &r["polylines"][0];
    assert_eq!(p["point_count"], 64);
    assert_eq!(p["simplified"], true);
    assert_eq!(p["points"].as_array().unwrap().len(), 16);
    // A regular 64-gon of circumradius 1.
    let a = 32.0 * (2.0 * std::f64::consts::PI / 64.0).sin();
    assert_near(p["area"].as_f64().unwrap(), a, 1e-4);
}

#[test]
fn contacts_find_touching_overlapping_and_floating_parts() {
    let mut s = Session::new();
    boxed(&mut s, "crate", [1.0, 1.0, 1.0], [0.0, 0.5, 0.0]);
    boxed(&mut s, "lid", [1.0, 0.1, 1.0], [0.0, 5.0, 0.0]);
    ok(
        &mut s,
        json!({"op":"place","object":"lid","target":"crate","mode":"on"}),
    );
    boxed(&mut s, "nail", [0.02, 0.3, 0.02], [0.0, 1.0, 0.0]);
    boxed(&mut s, "balloon", [0.2, 0.2, 0.2], [3.0, 2.0, 0.0]);
    boxed(&mut s, "stake", [0.1, 1.0, 0.1], [-2.0, 0.2, 0.0]);
    let r = ok(&mut s, json!({"op":"contacts","ground":true}));
    let c = &r["contacts"];
    let pairs = c["pairs"].as_array().unwrap();
    let find = |a: &str, b: &str| {
        pairs
            .iter()
            .find(|p| p["a"] == a && p["b"] == b)
            .unwrap_or_else(|| panic!("no pair {a}-{b}: {c}"))
    };
    assert_eq!(find("crate", "lid")["kind"], "touching");
    let n = find("crate", "nail");
    assert_eq!(n["kind"], "overlapping");
    assert_eq!(find("lid", "nail")["kind"], "overlapping");
    assert_eq!(pairs.len(), 3, "{c}");
    assert_eq!(c["isolated"], json!(["balloon"]));
    assert_eq!(c["grounded"], json!(["crate"]));
    assert_eq!(c["below_ground"], json!(["stake"]));
    // Without ground, the stake floats too; a subset only checks those.
    let r = ok(
        &mut s,
        json!({"op":"contacts","objects":["crate","lid","stake"]}),
    );
    assert_eq!(r["contacts"]["isolated"], json!(["stake"]));
    assert!(r["contacts"].get("grounded").is_none());
}

#[test]
fn clearance_matches_box_formula_on_random_pairs() {
    // Axis-aligned boxes: distance = |per-axis gaps|; overlap depth = the
    // smallest per-axis push-out. A fixed LCG keeps it reproducible.
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut rnd = move || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((seed >> 33) as f64 / (1u64 << 31) as f64) as f32
    };
    for case in 0..40 {
        let mut s = Session::new();
        let sa = [0.2 + rnd(), 0.2 + rnd(), 0.2 + rnd()];
        let sb = [0.2 + rnd(), 0.2 + rnd(), 0.2 + rnd()];
        let cb = [3.0 * rnd() - 1.5, 3.0 * rnd() - 1.5, 3.0 * rnd() - 1.5];
        boxed(&mut s, "a", sa, [0.0; 3]);
        boxed(&mut s, "b", sb, cb);
        let mut gap2 = 0.0f64;
        let mut push = f64::INFINITY;
        for k in 0..3 {
            let (amin, amax) = (-sa[k] as f64 / 2.0, sa[k] as f64 / 2.0);
            let (bmin, bmax) = (
                cb[k] as f64 - sb[k] as f64 / 2.0,
                cb[k] as f64 + sb[k] as f64 / 2.0,
            );
            let g = (bmin - amax).max(amin - bmax).max(0.0);
            gap2 += g * g;
            push = push.min((bmax - amin).min(amax - bmin));
        }
        let c = clearance(&mut s, "a", "b");
        if gap2 > 1e-8 {
            assert_eq!(c["overlap"], false, "case {case}: {c}");
            assert_near(c["distance"].as_f64().unwrap(), gap2.sqrt(), 2e-5);
        } else if push > 1e-4 {
            assert_eq!(c["overlap"], true, "case {case}: {c}");
            assert_near(c["depth"].as_f64().unwrap(), push, 2e-5);
        }
        // Rest a on b: then they touch.
        ok(
            &mut s,
            json!({"op":"place","object":"a","target":"b","mode":"on"}),
        );
        let c = clearance(&mut s, "a", "b");
        assert_eq!(c["touching"], true, "case {case}: {c}");
        let (lo, _) = bbox(&mut s, "a");
        assert_near(lo[1], cb[1] as f64 + sb[1] as f64 / 2.0, 2e-5);
    }
}
