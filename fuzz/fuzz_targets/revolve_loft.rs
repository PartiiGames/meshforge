//! `revolve` / `lathe` / `loft` through the command API (the kernel ops are
//! fuzzed directly in `shapes`), then an edit on one of their tagged face
//! groups. Checks: the face prediction the budget uses is an upper bound of
//! what was built; `"closed": true` means no boundary edges; the session
//! invariants (valid, finite, within budget) hold after every command.
#![no_main]

mod common;

use common::{check_session, is_closed, Bytes};
use libfuzzer_sys::fuzz_target;
use meshforge::command::{Command, Session, SessionOptions};
use serde_json::{json, Value};

fn pt2(b: &mut Bytes) -> Value {
    json!([b.f32_in(-0.8, 0.8), b.f32_in(-0.8, 0.8)])
}

fn revolve(b: &mut Bytes, lathe: bool) -> Value {
    let n = b.below(20);
    // Profile points: r on a coarse grid (axis points and repeats common).
    let profile: Vec<Value> = (0..n)
        .map(|_| json!([b.f32_in(0.0, 0.8), b.f32_in(0.0, 1.6)]))
        .collect();
    let mut c = json!({"op": if lathe {"lathe"} else {"revolve"}, "profile": profile});
    let flags = b.u8();
    if flags & 1 != 0 {
        c["segments"] = json!(b.u16() % 80);
    }
    if flags & 2 != 0 {
        c["angle_deg"] = json!(b.f32_in(0.0, 400.0));
    }
    if flags & 4 != 0 {
        c["axis"] = json!(["x", "y", "z"][b.below(3)]);
    }
    if flags & 8 != 0 {
        c["closed"] = json!(b.bool());
    }
    if flags & 16 != 0 {
        c["caps"] = json!(b.bool());
    }
    if flags & 32 != 0 {
        let k = b.below(4);
        c["sharp"] = json!((0..k).map(|_| b.below(n + 2)).collect::<Vec<_>>());
    }
    if flags & 64 != 0 {
        c["center"] = json!([
            b.f32_in(-2.0, 2.0),
            b.f32_in(-2.0, 2.0),
            b.f32_in(-2.0, 2.0)
        ]);
    }
    c
}

fn loft(b: &mut Bytes) -> Value {
    let ns = b.below(6);
    let mut secs = Vec::new();
    for _ in 0..ns {
        let flags = b.u8();
        let mut s = json!({});
        if flags & 1 != 0 || secs.is_empty() && flags & 2 == 0 {
            let n = b.below(12);
            s["points"] = json!((0..n).map(|_| pt2(b)).collect::<Vec<_>>());
        }
        if flags & 4 != 0 {
            s["y"] = json!(b.f32_in(-1.0, 3.0));
        }
        if flags & 8 != 0 {
            s["offset"] = json!([
                b.f32_in(-1.0, 1.0),
                b.f32_in(-1.0, 1.0),
                b.f32_in(-1.0, 1.0)
            ]);
        }
        if flags & 16 != 0 {
            s["scale"] = if b.bool() {
                json!(b.f32_in(-1.0, 2.0))
            } else {
                json!([b.f32_in(-1.0, 2.0), b.f32_in(-1.0, 2.0)])
            };
        }
        if flags & 32 != 0 {
            s["rotate_deg"] = if b.bool() {
                json!(b.f32_in(-180.0, 180.0))
            } else {
                json!([
                    b.f32_in(-180.0, 180.0),
                    b.f32_in(-180.0, 180.0),
                    b.f32_in(-180.0, 180.0)
                ])
            };
        }
        secs.push(s);
    }
    let mut c = json!({"op": "loft", "sections": secs});
    if b.bool() {
        c["caps"] = json!(b.bool());
    }
    c
}

/// An edit on a tagged face group of the new object.
fn edit(b: &mut Bytes, obj: &str) -> Vec<Value> {
    let tag = [
        "cap",
        "cap_top",
        "cap_bottom",
        "cap_start",
        "cap_end",
        "side",
        "inner",
        "top",
    ][b.below(8)];
    let sel = json!({"op":"select","object":obj,"select":{"tag":tag}});
    let op = match b.u8() % 4 {
        0 => {
            json!({"op":"inset","object":obj,"thickness":b.finite_in(0.0, 0.2),"depth":b.finite_in(-0.2, 0.2),"individual":b.bool()})
        }
        1 => json!({"op":"extrude","object":obj,"distance":b.finite_in(-0.5, 0.5)}),
        2 => {
            json!({"op":"bevel","object":obj,"select":{"edges":"border","of":{"tag":tag}},"width":b.finite_in(0.0, 0.1),"segments":1 + b.below(4)})
        }
        _ => json!({"op":"subdivide","object":obj,"levels":1}),
    };
    vec![sel, op]
}

fuzz_target!(|data: &[u8]| {
    let mut b = Bytes::new(data);
    let mut s = Session::with_options(SessionOptions {
        max_faces: 4000,
        max_total_faces: 8000,
        ..Default::default()
    });
    let rounds = 1 + b.below(3);
    for _ in 0..rounds {
        let v = match b.u8() % 3 {
            0 => revolve(&mut b, false),
            1 => revolve(&mut b, true),
            _ => loft(&mut b),
        };
        let Ok(cmd) = serde_json::from_value::<Command>(v.clone()) else {
            // NaN coordinates serialise as null and fail to parse: fine.
            continue;
        };
        let pred = s.predict_faces(&cmd);
        match s.apply(cmd) {
            Ok(r) => {
                let name = r.object.clone().expect("shape result names its object");
                let m = &s.object(&name).expect("created object exists").mesh;
                let faces = m.num_faces() as u64;
                if let Some(p) = pred {
                    assert!(faces <= p, "{v}: built {faces} faces, budget predicted {p}");
                }
                if r.closed == Some(true) {
                    assert!(
                        is_closed(m),
                        "{v}: reply says closed, mesh has boundary edges"
                    );
                }
                check_session(&s, &v.to_string());
                for e in edit(&mut b, &name) {
                    let out = s.apply_json(&e.to_string());
                    let rv: Value = serde_json::from_str(&out).expect("reply is JSON");
                    assert!(rv.get("ok").is_some_and(Value::is_boolean), "{out}");
                    check_session(&s, &e.to_string());
                }
            }
            Err(e) => {
                let j = meshforge::command::error_json(&e);
                assert!(
                    j.get("hint")
                        .is_some_and(|h| !h.as_str().unwrap_or("").is_empty()),
                    "error without hint: {j}"
                );
                check_session(&s, "after an error");
            }
        }
    }
});
