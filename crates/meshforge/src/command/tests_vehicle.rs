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

const PARTS: [&str; 5] = [
    "body",
    "wheel_front_left",
    "wheel_front_right",
    "wheel_rear_left",
    "wheel_rear_right",
];

/// The JSON chunk of an exported file.
fn doc(s: &mut Session) -> Value {
    let r = ok(s, json!({"op":"export_glb"}));
    let b = crate::io::base64::decode(r["glb_base64"].as_str().unwrap()).unwrap();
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
    assert!(report.open.is_empty() && report.inside_out.is_empty(), "{report:?}");
    assert!(report.lowest.abs() < 1e-3);
}

/// Nothing floats at the ends of the sliders either, near or far.
#[test]
fn every_part_is_held_at_the_ends_of_the_sliders() {
    for w in [0.75, 1.35] {
        for c in [0.7, 1.4] {
            for r in [0.7, 2.5] {
                for far in [false, true] {
                    let mut s = Session::new();
                    let v = json!({"op":"vehicle","wheel_size":w,"cabin_height":c,"ride_height":r,"far":far,
                        "roof_rack":true,"spoiler":true,"spare_wheel":true});
                    ok(&mut s, v.clone());
                    if !far {
                        for o in PARTS {
                            let q = ok(&mut s, json!({"op":"query","object":o,"include":["validate"]}));
                            assert_eq!(q["query"]["validate"]["valid"], true, "{v} {o}: {}", q["query"]["validate"]["errors"]);
                        }
                    }
                    let report = s.part_report(0.01, &|_| false);
                    assert_eq!(report.floating.as_ref().map(Vec::len), Some(0), "{v}: {report:?}");
                    assert!(report.inside_out.is_empty(), "{v}");
                }
            }
        }
    }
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
    // The mesh lies around its own origin.
    let a = d["meshes"][1]["primitives"][0]["attributes"]["POSITION"].as_u64().unwrap();
    let a = &d["accessors"][a as usize];
    for k in 0..3 {
        let (lo, hi) = (a["min"][k].as_f64().unwrap(), a["max"][k].as_f64().unwrap());
        assert!((lo + hi).abs() < 1e-3, "{a}");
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
