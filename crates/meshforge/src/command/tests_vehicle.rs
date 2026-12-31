//! Command tests for `vehicle`.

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

const STYLES: [&str; 7] = ["car", "pickup", "van", "bus", "truck", "sports", "tractor"];

const PARTS: [&str; 5] = [
    "body",
    "wheel_front_left",
    "wheel_front_right",
    "wheel_rear_left",
    "wheel_rear_right",
];

/// The session as a file, base64.
fn file(s: &mut Session) -> String {
    let r = ok(s, json!({"op":"export_glb"}));
    r["glb_base64"].as_str().unwrap().to_string()
}

fn read(file: &str) -> Session {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"import_gltf","data":file}));
    s
}

/// Where an object's origin is in the scene.
fn origin(s: &Session, name: &str) -> [f64; 3] {
    s.object(name).unwrap_or_else(|| panic!("no {name}")).frame().t
}

fn close(a: [f64; 3], b: [f64; 3]) -> bool {
    a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-5)
}

/// Keys a quarter turn about x and checks it with [`turns`].
fn roll(s: &mut Session, name: &str) {
    for (t, a) in [(0, 0), (1, 90)] {
        ok(s, json!({"op":"keyframe","action":"roll","object":name,"time":t,"transform":{"euler":[a,0,0]}}));
    }
    turns(s, name);
}

/// In the action `roll`, `name` turns about its own x axis through its own
/// origin, which is the middle of the wheel.
fn turns(s: &mut Session, name: &str) {
    let f = s.object(name).unwrap().frame();
    let c = f.t.map(|x| x as f32);
    let along = |v: [f64; 3]| f.vector(v).map(|x| x as f32);
    let (x, y, z) = (along([1.0, 0.0, 0.0]), along([0.0, 1.0, 0.0]), along([0.0, 0.0, 1.0]));
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    // One scale for all axes, and the wheel's own coordinates of a point.
    let k2 = dot(x, x);
    let own = |p: &[f32; 3]| {
        let d = [p[0] - c[0], p[1] - c[1], p[2] - c[2]];
        [dot(d, x) / k2, dot(d, y) / k2, dot(d, z) / k2]
    };
    let mut at = |t: f32| {
        ok(s, json!({"op":"sample_action","action":"roll","time":t}));
        let m = s.display_mesh(name).unwrap();
        m.positions().iter().map(own).collect::<Vec<_>>()
    };
    let rest = at(0.0);
    for k in [1, 2] {
        let lo = rest.iter().map(|p| p[k]).fold(f32::MAX, f32::min);
        let hi = rest.iter().map(|p| p[k]).fold(f32::MIN, f32::max);
        assert!((lo + hi).abs() < 2e-3 && hi > 0.1, "{name}: {lo} {hi}");
    }
    for t in [0.5f32, 1.0] {
        let (sn, cs) = (90.0 * t).to_radians().sin_cos();
        for (p, q) in rest.iter().zip(at(t)) {
            let want = [p[0], p[1] * cs - p[2] * sn, p[1] * sn + p[2] * cs];
            assert!((0..3).all(|k| (q[k] - want[k]).abs() < 1e-4), "{name} at {t}: {q:?}, not {want:?}");
        }
    }
}

/// The JSON chunk of an exported file.
fn doc(s: &mut Session) -> Value {
    let b = crate::io::base64::decode(&file(s)).unwrap();
    let n = u32::from_le_bytes(b[12..16].try_into().unwrap()) as usize;
    serde_json::from_slice(&b[20..20 + n]).unwrap()
}

#[test]
fn five_objects_four_materials_and_tags() {
    let mut s = Session::new();
    let r = ok(&mut s, json!({"op":"vehicle","color":"blue"}));
    assert_eq!(r["created_objects"], json!(PARTS));
    for t in ["body", "glass", "headlights", "taillights", "tyre", "rim", "mirrors"] {
        assert!(
            r["new_tags"].as_array().unwrap().contains(&json!(t)),
            "{t}: {r}"
        );
    }
    let names: Vec<&str> = s.materials().iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["paint", "glass", "trim", "lights"]);
    for o in PARTS {
        let q = ok(&mut s, json!({"op":"query","object":o,"include":["counts","closed","validate"]}));
        assert_eq!(q["query"]["validate"]["valid"], true, "{q}");
        assert_eq!(q["query"]["closed"], true, "{q}");
    }
    let report = s.part_report(0.01, &|_| false);
    assert_eq!(report.floating.as_ref().map(Vec::len), Some(0), "{report:?}");
    assert!(report.open.is_empty() && report.inside_out == Some(vec![]), "{report:?}");
    assert!(report.lowest.abs() < 1e-3);
}

/// Nothing floats at the ends of the sliders either, near or far, and every
/// object is valid there.
#[test]
fn every_part_is_held_at_the_ends_of_the_sliders() {
    let mut bad = Vec::new();
    for (style, w) in STYLES.into_iter().flat_map(|s| [(s, 0.75), (s, 1.35)]) {
        for c in [0.7, 1.4] {
            for r in [0.7, 2.5] {
                for far in [false, true] {
                    let mut s = Session::new();
                    let v = json!({"op":"vehicle","style":style,"wheel_size":w,"cabin_height":c,"ride_height":r,"far":far,
                        "roof_rack":true,"spoiler":true,"spare_wheel":true});
                    ok(&mut s, v.clone());
                    for o in PARTS {
                        let q = ok(&mut s, json!({"op":"query","object":o,"include":["validate"]}));
                        if q["query"]["validate"]["valid"] != true {
                            bad.push(format!("{v} {o}: {}", q["query"]["validate"]["errors"]));
                        }
                    }
                    let report = s.part_report(0.01, &|_| false);
                    if report.floating.as_ref().map(Vec::len) != Some(0) || report.inside_out != Some(vec![]) {
                        bad.push(format!("{v}: {report:?}"));
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "{} faults:\n{}", bad.len(), bad.join("\n"));
}

#[test]
fn wheels_are_exported_about_their_hubs() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"vehicle"}));
    let d = doc(&mut s);
    let nodes = d["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 5);
    assert_eq!(nodes[0]["translation"], Value::Null);
    let at = |n: &str| -> Vec<f64> {
        let n = nodes.iter().find(|x| x["name"] == n).unwrap();
        let t = n["translation"].as_array().unwrap();
        t.iter().map(|x| x.as_f64().unwrap()).collect()
    };
    let (fl, fr, rl) = (at(PARTS[1]), at(PARTS[2]), at(PARTS[3]));
    assert!(fl[0] > 0.5 && (fl[0] + fr[0]).abs() < 1e-4 && fl[2] > 1.0 && rl[2] < -1.0);
    assert!((fl[1] - 0.345).abs() < 1e-3, "{fl:?}");
    // All under the body, which is the only root.
    assert_eq!(d["scenes"][0]["nodes"], json!([0]));
    assert_eq!(nodes[0]["children"], json!([1, 2, 3, 4]));
    // The mesh lies around its own origin: exactly across the axle; along it
    // the near tyre reaches 6 mm further out than in.
    let a = d["meshes"][1]["primitives"][0]["attributes"]["POSITION"].as_u64().unwrap();
    let a = &d["accessors"][a as usize];
    for k in 0..3 {
        let (lo, hi) = (a["min"][k].as_f64().unwrap(), a["max"][k].as_f64().unwrap());
        assert!((lo + hi).abs() < if k == 0 { 0.01 } else { 1e-3 }, "{a}");
    }
    // Moved wheels are written where they are now.
    ok(&mut s, json!({"op":"transform","object":"wheel_front_left","target":"object","translate":[0,1,0]}));
    let d = doc(&mut s);
    let y = d["nodes"][1]["translation"][1].as_f64().unwrap();
    assert!((y - 1.345).abs() < 1e-3, "{y}");
    // Read back, everything is where it was.
    let r = ok(&mut s, json!({"op":"export_glb"}));
    let mut t = Session::new();
    ok(&mut t, json!({"op":"import_gltf","data":r["glb_base64"]}));
    let (a, b) = (s.object(PARTS[1]).unwrap(), t.object(PARTS[1]).unwrap());
    let (a, b) = (a.mesh.bounding_box().unwrap(), b.mesh.bounding_box().unwrap());
    for k in 0..3 {
        assert!((a.min[k] - b.min[k]).abs() < 1e-4 && (a.max[k] - b.max[k]).abs() < 1e-4);
    }
}

/// The far version has the near one's nodes: names, parents and places.
#[test]
fn near_and_far_have_the_same_nodes() {
    for v in [
        json!({"op":"vehicle"}),
        json!({"op":"vehicle","name":"taxi","length":3.3,"center":[3,0.5,-2],"wheel_size":1.35,"ride_height":2.5}),
        json!({"op":"vehicle","wheel_size":0.75,"ride_height":0.7,"seed":2}),
    ] {
        let place = |far: bool| {
            let mut s = Session::new();
            let mut v = v.clone();
            v["far"] = json!(far);
            ok(&mut s, v);
            let mut n = doc(&mut s)["nodes"].clone();
            for n in n.as_array_mut().unwrap() {
                n.as_object_mut().unwrap().remove("mesh");
            }
            n
        };
        assert_eq!(place(false), place(true), "{v}");
    }
}

/// The body's origin is the vehicle's place on the ground, and what moves
/// the body moves the wheels.
#[test]
fn the_wheels_follow_the_body() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"vehicle"}));
    let home = PARTS.map(|n| origin(&s, n));
    assert_eq!(home[0], [0.0; 3]);
    let mut t = Session::new();
    ok(&mut t, json!({"op":"vehicle","center":[3,0,-2]}));
    ok(&mut s, json!({"op":"set_transform","object":"body","translate":[3,0,-2]}));
    for (n, h) in PARTS.iter().zip(home) {
        let to = [h[0] + 3.0, h[1], h[2] - 2.0];
        assert!(close(origin(&s, n), to) && close(origin(&t, n), to), "{n}");
        let (a, b) = (s.object(n).unwrap(), t.object(n).unwrap());
        let (a, b) = (a.mesh.bounding_box().unwrap(), b.mesh.bounding_box().unwrap());
        for k in 0..3 {
            assert!((a.min[k] - b.min[k]).abs() < 1e-4 && (a.max[k] - b.max[k]).abs() < 1e-4, "{n}");
        }
    }
    // Turned round, too.
    ok(&mut s, json!({"op":"set_transform","object":"body","translate":[0,0,0],"rotate_deg":[0,180,0]}));
    let h = home[1];
    assert!(close(origin(&s, PARTS[1]), [-h[0], h[1], -h[2]]));
}

/// A wheel turns about its hub when it is keyed, near and far, in the
/// session and in the file, also when it was placed first.
#[test]
fn a_wheel_rolls_about_its_hub() {
    for far in [false, true] {
        let mut s = Session::new();
        ok(&mut s, json!({"op":"vehicle","far":far}));
        // Another object's action changes nothing.
        ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"sign","center":[4,0.5,0]}));
        ok(&mut s, json!({"op":"keyframe","action":"wave","object":"sign","time":0,"transform":{"euler":[0,10,0]}}));
        let hubs = PARTS.map(|n| origin(&s, n));
        let t = read(&file(&mut s));
        for (n, h) in PARTS.iter().zip(hubs) {
            assert!(close(origin(&t, n), h), "{n} far {far}");
        }
        roll(&mut s, PARTS[1]);
        // Placed, then keyed: by itself and with the body.
        ok(&mut s, json!({"op":"transform","object":PARTS[3],"target":"object","translate":[0,0.5,0]}));
        ok(&mut s, json!({"op":"set_transform","object":"body","translate":[1,0,2]}));
        roll(&mut s, PARTS[3]);
        turns(&mut s, PARTS[1]);
        let want = PARTS.map(|n| origin(&s, n));
        let h = hubs[3];
        assert!(close(want[3], [h[0] + 1.0, h[1] + 0.5, h[2] + 2.0]), "{:?}", want[3]);
        let mut t = read(&file(&mut s));
        for (n, h) in PARTS.iter().zip(want) {
            assert!(close(origin(&t, n), h), "{n} far {far}: {:?}, not {h:?}", origin(&t, n));
        }
        turns(&mut t, PARTS[1]);
        turns(&mut t, PARTS[3]);
    }
}

/// A file read back keeps the hubs and parents, and its wheels can be keyed.
#[test]
fn hubs_come_back_from_a_file() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"vehicle","center":[2,0,1]}));
    let mut t = read(&file(&mut s));
    for n in PARTS {
        assert!(close(origin(&s, n), origin(&t, n)), "{n}");
        let parent = |s: &Session| s.object(n).unwrap().node().and_then(|x| x.parent.clone());
        assert_eq!(parent(&s), parent(&t), "{n}");
        assert_eq!(parent(&t).is_some(), n != "body", "{n}");
    }
    roll(&mut t, PARTS[2]);
    turns(&mut read(&file(&mut t)), PARTS[2]);
}

/// Read into a session that has a `body` and an action already: the car's
/// body gets another name, its wheels stay with it and at their hubs.
#[test]
fn hubs_come_into_a_session_in_use() {
    let mut car = Session::new();
    ok(&mut car, json!({"op":"vehicle","center":[2,0,1]}));
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"body","center":[-3,0.5,0]}));
    for (t, a) in [(0, 0), (1, 40)] {
        ok(&mut s, json!({"op":"keyframe","action":"sway","object":"body","time":t,"transform":{"euler":[0,a,0]}}));
    }
    let r = ok(&mut s, json!({"op":"import_gltf","data":file(&mut car)}));
    let new = r["created_objects"].as_array().unwrap();
    let body = new.iter().filter_map(Value::as_str).find(|n| n.starts_with("body")).unwrap();
    assert_ne!(body, "body");
    assert!(close(origin(&s, body), origin(&car, "body")));
    for n in &PARTS[1..] {
        assert!(close(origin(&s, n), origin(&car, n)), "{n}");
        assert_eq!(s.object(n).unwrap().node().unwrap().parent.as_deref(), Some(body), "{n}");
    }
    roll(&mut s, PARTS[1]);
    let mut t = read(&file(&mut s));
    assert!(close(origin(&t, PARTS[1]), origin(&car, PARTS[1])));
    turns(&mut t, PARTS[1]);
}

/// A car that is scaled or turned, before or after its wheel is keyed: the
/// wheel turns about its own axle at its own hub, in the session and the file.
#[test]
fn wheels_roll_on_a_turned_and_scaled_car() {
    for place in [
        json!({"translate":[1,0,2],"rotate_deg":[0,90,0]}),
        json!({"scale":2.5}),
        json!({"translate":[-4,1,0.5],"rotate_deg":[10,-35,5],"scale":0.6}),
    ] {
        for keyed_first in [false, true] {
            let mut s = Session::new();
            ok(&mut s, json!({"op":"vehicle"}));
            let home = PARTS.map(|n| origin(&s, n));
            if keyed_first {
                roll(&mut s, PARTS[1]);
            }
            let mut c = place.clone();
            c["op"] = json!("set_transform");
            c["object"] = json!("body");
            ok(&mut s, c);
            if keyed_first {
                turns(&mut s, PARTS[1]);
            } else {
                roll(&mut s, PARTS[1]);
            }
            // Where the body's transform takes the hubs.
            let f = s.object("body").unwrap().frame();
            let mut t = read(&file(&mut s));
            for (n, h) in PARTS.iter().zip(home) {
                let to = f.apply(h);
                assert!(close(origin(&s, n), to), "{place} {keyed_first} {n}");
                assert!(close(origin(&t, n), to), "{place} {keyed_first} {n}: {:?}, not {to:?}", origin(&t, n));
            }
            turns(&mut t, PARTS[1]);
        }
    }
}

/// At the largest size a gap of half a millimetre on a life-size car is a
/// centimetre, which `check` calls floating: every part really touches.
#[test]
fn every_part_touches_at_the_largest_size() {
    let mut bad = Vec::new();
    let sliders = [(1.0, 1.0, 1.0), (0.75, 0.7, 0.7), (1.35, 1.4, 2.5), (0.75, 1.4, 2.5), (1.35, 0.7, 0.7)];
    for (style, (w, c, r)) in STYLES.into_iter().flat_map(|s| sliders.map(|k| (s, k))) {
        for far in [false, true] {
            let mut s = Session::new();
            let v = json!({"op":"vehicle","style":style,"length":100,"wheel_size":w,"cabin_height":c,"ride_height":r,"far":far,
                "roof_rack":true,"spoiler":true,"spare_wheel":true});
            ok(&mut s, v.clone());
            let report = s.part_report(0.01, &|_| false);
            if report.floating.as_ref().map(Vec::len) != Some(0) {
                bad.push(format!("{v}: {:?}", report.floating));
            }
        }
    }
    assert!(bad.is_empty(), "{} faults:\n{}", bad.len(), bad.join("\n"));
}

/// A copy of a wheel, linked or not, has its own hub.
#[test]
fn a_copied_wheel_has_its_own_hub() {
    for linked in [false, true] {
        let mut s = Session::new();
        ok(&mut s, json!({"op":"vehicle"}));
        ok(&mut s, json!({"op":"duplicate","object":PARTS[1],"name":"extra","linked":linked,"translate":[0,0,-1]}));
        let h = origin(&s, PARTS[1]);
        let to = [h[0], h[1], h[2] - 1.0];
        assert!(close(origin(&s, "extra"), to), "linked {linked}: {:?}", origin(&s, "extra"));
        let node = s.object("extra").unwrap().node().unwrap();
        assert_eq!(node.parent.as_deref(), Some("body"));
        roll(&mut s, "extra");
        let mut t = read(&file(&mut s));
        assert!(close(origin(&t, "extra"), to) && close(origin(&t, PARTS[1]), h));
        turns(&mut t, "extra");
    }
}

/// `ride_height` below what small wheels allow is built as the lowest, and
/// says so; the value it names passes.
#[test]
fn a_ride_height_that_changes_nothing_is_said() {
    let low = |w: f32, r: f64| {
        let mut s = Session::new();
        let v = ok(&mut s, json!({"op":"vehicle","wheel_size":w,"ride_height":r}));
        let b = s.object("body").unwrap().mesh.bounding_box().unwrap();
        (v["warnings"].to_string(), b.min[1])
    };
    let (w, y) = low(0.75, 0.7);
    assert!(w.contains("ride_height 0.7") && w.contains("0.82"), "{w}");
    let (none, at) = low(0.75, 0.82);
    assert!(!none.contains("ride_height") && (at - y).abs() < 3e-3, "{none} {at} {y}");
    for (w, r) in [(0.92, 0.7), (1.0, 0.7), (1.35, 0.7), (0.75, 1.0)] {
        assert!(!low(w, r).0.contains("ride_height"), "{w} {r}");
    }
}

/// A brief batch keeps the vehicle's line: its part tags are what edits
/// select by.
#[test]
fn a_brief_batch_keeps_the_tags() {
    let mut s = Session::new();
    let batch = json!([
        {"op":"vehicle","reply":"brief"},
        {"op":"create_primitive","kind":"cube","name":"kerb","center":[3,0.5,0],"reply":"brief"}
    ]);
    let out = run(&mut s, batch);
    assert_eq!(out["ok"], true, "{out}");
    let tags = out["results"][0]["new_tags"].as_array().unwrap_or_else(|| panic!("{out}"));
    assert!(tags.contains(&json!("headlights")) && tags.contains(&json!("tyre")), "{out}");
}

/// The words of the schema name every tag there is.
#[test]
fn every_tag_is_documented() {
    let words = schema::op_spec("vehicle").unwrap().summary;
    let words: Vec<&str> = words.split(|c: char| !c.is_ascii_lowercase() && c != '_').collect();
    for style in STYLES {
        let mut s = Session::new();
        let r = ok(&mut s, json!({"op":"vehicle","style":style,"roof_rack":true,"spoiler":true,"spare_wheel":true}));
        for t in r["new_tags"].as_array().unwrap() {
            let t = t.as_str().unwrap();
            assert!(words.contains(&t), "{style} {t}");
        }
    }
}

/// The styles differ, their wheels turn, seeds vary them, and the saloon is
/// what no style, `car` and `sedan` all mean.
#[test]
fn styles() {
    let glb = |c: Value| {
        let mut s = Session::new();
        ok(&mut s, c);
        file(&mut s)
    };
    let car = glb(json!({"op":"vehicle"}));
    for same in ["car", "sedan"] {
        assert!(car == glb(json!({"op":"vehicle","style":same})), "{same}");
    }
    let mut seen = vec![car];
    for style in &STYLES[1..] {
        for seed in 0..3 {
            // One colour, so that shape alone must differ.
            let g = glb(json!({"op":"vehicle","style":style,"seed":seed,"color":"red"}));
            assert!(!seen.contains(&g), "{style} {seed}");
            seen.push(g);
        }
        let mut s = Session::new();
        let r = ok(&mut s, json!({"op":"vehicle","style":style}));
        assert_eq!(r["created_objects"], json!(PARTS));
        assert_eq!(s.materials().len(), 4, "{style}");
        for w in &PARTS[1..] {
            roll(&mut s, w);
        }
    }
    let mut s = Session::new();
    let e = err(&mut s, json!({"op":"vehicle","style":"spaceship"}));
    assert_eq!(e["field"], "style", "{e}");
    for style in STYLES {
        assert!(e["expected"].as_str().unwrap().contains(style), "{style}: {e}");
    }
}

/// The bytes the released 0.8.0 writes for these cars, the file's JSON (which
/// names the version) aside: the shape, its corners and both pictures.
#[test]
fn the_car_is_the_one_of_080() {
    for (c, want) in [
        (json!({"op":"vehicle"}), 0u64),
        (json!({"op":"vehicle","far":true}), 0),
        (
            json!({"op":"vehicle","color":"blue","length":3.7,"seed":7,"wheel_size":1.2,"cabin_height":0.8,"ride_height":1.6,"roof_rack":true,"spoiler":true,"spare_wheel":true}),
            0,
        ),
    ] {
        let mut s = Session::new();
        ok(&mut s, c.clone());
        let b = crate::io::base64::decode(&file(&mut s)).unwrap();
        let n = u32::from_le_bytes(b[12..16].try_into().unwrap()) as usize;
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for x in &b[20 + n..] {
            h = (h ^ u64::from(*x)).wrapping_mul(0x100_0000_01b3);
        }
        println!("CAR080 {h:#018x} {c}");
        assert!(want == 0 || h == want, "{h:#018x} {c}");
    }
}

#[test]
fn names_do_not_clash() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"vehicle","name":"taxi","color":"yellow"}));
    assert!(s.object("taxi_wheel_rear_left").is_some());
    ok(&mut s, json!({"op":"vehicle"}));
    assert!(s.object("wheel_rear_left").is_some());
    let r = ok(&mut s, json!({"op":"vehicle","color":"white","center":[3,0,0]}));
    assert_eq!(r["created_objects"][0], "vehicle2_body");
    // Each keeps its own paint; glass, trim and lamps are shared.
    let paints = s.materials().iter().filter(|m| m.name.starts_with("paint")).count();
    assert_eq!((paints, s.materials().len()), (3, 6));
    let before = s.objects().len();
    err(&mut s, json!({"op":"vehicle","name":"taxi"}));
    assert_eq!(s.objects().len(), before);
}

#[test]
fn colours_by_name_number_and_seed() {
    let paint = |v: Value| {
        let mut s = Session::new();
        ok(&mut s, v);
        s.materials()[0].color
    };
    let red = paint(json!({"op":"vehicle","color":"Red"}));
    assert_eq!(red, paint(json!({"op":"vehicle"})));
    assert_ne!(red, paint(json!({"op":"vehicle","seed":1})));
    assert_eq!(paint(json!({"op":"vehicle","color":[0.1,0.2,0.3]}))[..3], [0.1, 0.2, 0.3]);
    let c = paint(json!({"op":"vehicle","color":"#ff8000"}));
    assert!(c[0] == 1.0 && (c[1] - 0.2159).abs() < 1e-3 && c[2] == 0.0, "{c:?}");
    let mut s = Session::new();
    for bad in [json!("octarine"), json!("#12345"), json!("#gggggg"), json!([2, 0, 0]), json!("é".repeat(500))] {
        let e = err(&mut s, json!({"op":"vehicle","color":bad}));
        assert_eq!(e["field"], "color", "{e}");
        assert!(e.to_string().len() < 700, "{e}");
    }
    assert!(s.objects().is_empty() && s.materials().is_empty());
}

#[test]
fn refused_over_the_face_limit_and_undone_in_one_step() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"set_limits","max_faces":1000}));
    let e = err(&mut s, json!({"op":"vehicle"}));
    assert!(e.to_string().contains("far"), "{e}");
    assert!(s.objects().is_empty());
    let mut s = Session::new();
    let r = ok(&mut s, json!({"op":"vehicle"}));
    let faces: usize = s.objects().iter().map(|o| o.mesh.num_faces()).sum();
    assert_eq!(r["created_objects"].as_array().unwrap().len(), 5);
    let c: Command = serde_json::from_value(json!({"op":"vehicle"})).unwrap();
    let p = vehicle_cmd::params_of(&c).unwrap();
    assert_eq!(crate::ops::predict_vehicle_faces(&p), Some(faces as u64));
    ok(&mut s, json!({"op":"undo"}));
    assert!(s.objects().is_empty() && s.materials().is_empty());
}

#[test]
fn bad_sliders_say_what_is_allowed() {
    let mut s = Session::new();
    for (k, v) in [
        ("length", json!(1e9)),
        ("wheel_size", json!(0)),
        ("cabin_height", json!(9)),
        ("ride_height", json!(-3)),
        ("center", json!([1e30, 0, 0])),
    ] {
        let mut c = json!({"op":"vehicle"});
        c[k] = v;
        let e = err(&mut s, c);
        assert!(e["field"].as_str().unwrap().starts_with(k), "{e}");
    }
}
