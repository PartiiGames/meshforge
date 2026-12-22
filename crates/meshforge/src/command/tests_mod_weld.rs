//! Command tests for the weld, smooth and cast modifiers (mod-weld track).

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

#[test]
fn weld_smooth_cast_stack_round_trip_and_apply() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"a"}),
    );
    // Subdivide, cast to a sphere, smooth, weld: defaults fill in.
    let r = ok(
        &mut s,
        json!({"op":"set_modifiers","object":"a","modifiers":[
            {"type":"subdivide","levels":2},
            {"type":"cast","factor":1},
            {"type":"smooth","repeat":3,"axes":"xz"},
            {"type":"weld"}
        ]}),
    );
    let st = &r["modifiers"]["stack"];
    assert_eq!(st[1]["shape"], "sphere");
    assert_eq!(st[1]["size_from_radius"], true);
    assert_eq!(st[1]["radius"], 0.0);
    assert_eq!(st[2]["factor"], 0.5);
    assert_eq!(st[2]["axes"], "xz");
    assert_eq!(st[3]["mode"], "all");
    assert!((st[3]["distance"].as_f64().unwrap() - 1e-3).abs() < 1e-9);
    assert_eq!(r["modifiers"]["evaluated"]["faces"], 96);
    let stages = r["modifiers"]["stages"].as_array().unwrap();
    assert!(stages.iter().all(|x| x.get("error").is_none()), "{r}");
    // The weld finds nothing to merge on a closed sphere: a warning.
    assert!(
        stages[3]["warnings"].to_string().contains("nothing welded"),
        "{r}"
    );
    // The stack read back sets the same result.
    let saved = st.clone();
    let before = s.object("a").unwrap().evaluated().positions().to_vec();
    ok(&mut s, json!({"op":"set_modifiers","object":"a","modifiers":[]}));
    ok(&mut s, json!({"op":"set_modifiers","object":"a","modifiers":saved}));
    assert_eq!(s.object("a").unwrap().evaluated().positions(), &before[..]);
    // set_modifier changes one key.
    let r = ok(
        &mut s,
        json!({"op":"set_modifier","object":"a","index":1,"set":{"shape":"cuboid"}}),
    );
    assert_eq!(r["modifiers"]["stack"][1]["shape"], "cuboid");
    // Apply bakes the stack.
    let r = ok(&mut s, json!({"op":"apply_modifier","object":"a","all":true}));
    assert_eq!(r["counts"]["faces"], 96);
    assert!(s.object("a").unwrap().modifiers.is_empty());
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(s.object("a").unwrap().modifiers.len(), 4);
}

fn b64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in data.chunks(3) {
        let n = ((c[0] as u32) << 16)
            | ((*c.get(1).unwrap_or(&0) as u32) << 8)
            | *c.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            if k <= c.len() {
                s.push(A[((n >> (18 - 6 * k)) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

#[test]
fn weld_modifier_merges_a_split_cube() {
    let mut s = Session::new();
    // A cube whose six faces each own their four corners (OBJ).
    let quads = [
        [0, 2, 3, 1],
        [4, 5, 7, 6],
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 4, 6, 2],
        [1, 3, 7, 5],
    ];
    let mut obj = String::new();
    for q in quads {
        for c in q {
            obj += &format!("v {} {} {}\n", c & 1, (c >> 1) & 1, (c >> 2) & 1);
        }
    }
    for f in 0..6 {
        obj += &format!("f {} {} {} {}\n", 4 * f + 1, 4 * f + 2, 4 * f + 3, 4 * f + 4);
    }
    ok(
        &mut s,
        json!({"op":"import_obj","name":"split","data":b64(obj.as_bytes())}),
    );
    let n = s.object("split").unwrap().mesh.num_vertices();
    assert_eq!(n, 24);
    let r = ok(
        &mut s,
        json!({"op":"add_modifier","object":"split","modifier":{"type":"weld","distance":0.01}}),
    );
    assert_eq!(r["modifiers"]["stages"][0]["vertices"], 8);
    assert_eq!(r["modifiers"]["evaluated"]["faces"], 6);
    // connected: the copies share no edge.
    let r = ok(
        &mut s,
        json!({"op":"set_modifier","object":"split","index":0,"set":{"mode":"connected"}}),
    );
    assert_eq!(r["modifiers"]["stages"][0]["vertices"], 24);
}

#[test]
fn bad_keys_name_the_field() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"a"}),
    );
    for (m, field) in [
        (json!({"type":"weld","distance":-1}), "modifier.distance"),
        (json!({"type":"smooth","factor":20}), "modifier.factor"),
        (json!({"type":"smooth","repeat":5000}), "modifier.repeat"),
        (json!({"type":"smooth","axes":"xw"}), "modifier.axes"),
        (json!({"type":"cast","radius":-2}), "modifier.radius"),
        (json!({"type":"cast","size":-2}), "modifier.size"),
    ] {
        let e = err(
            &mut s,
            json!({"op":"add_modifier","object":"a","modifier":m}),
        );
        assert_eq!(e["field"], field, "{e}");
    }
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"a","modifier":{"type":"cast","shape":"cone"}}),
    );
    assert_eq!(e["code"], "parse", "{e}");
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"a","modifier":{"type":"weld","mode":"loose"}}),
    );
    assert_eq!(e["code"], "parse", "{e}");
}
