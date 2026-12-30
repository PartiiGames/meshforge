//! An edit of a mesh under modifiers must not take the whole stack over
//! `max_faces` or `max_total_faces` ([`Session::check_bases`]).

use super::Session;
use serde_json::{json, Value};

fn run(s: &mut Session, c: &Value) -> Value {
    serde_json::from_str(&s.apply_json(&c.to_string())).unwrap()
}

fn ok(s: &mut Session, c: Value) -> Value {
    let r = run(s, &c);
    assert_eq!(r["ok"], true, "{c}: {r}");
    r["result"].clone()
}

fn faces(s: &Session, n: &str) -> usize {
    s.object(n).unwrap().evaluated().num_faces()
}

fn array(n: u32) -> Value {
    json!({"type":"array","count":n,"offset":[2,0,0]})
}

/// A sphere of 128 faces (32 of them triangles) and its modifiers.
fn ball(modifiers: Value) -> Session {
    let mut s = Session::new();
    for c in [
        json!({"op":"create_primitive","kind":"uv_sphere","name":"a"}),
        json!({"op":"set_modifiers","object":"a","modifiers":modifiers}),
    ] {
        ok(&mut s, c);
    }
    s
}

fn limit(s: &mut Session, key: &str, n: u64) {
    let mut c = json!({"op":"set_limits"});
    c[key] = json!(n);
    ok(s, c);
}

/// What a refused command must leave: objects, history, limits.
fn state(s: &Session) -> (Vec<(String, crate::Mesh, Value)>, String) {
    let one = |o: &super::SessionObject| {
        let st = serde_json::to_value(o.modifiers.entries()).unwrap();
        (o.name.clone(), o.mesh.clone(), st)
    };
    let rest = format!("{:?} {} {}", s.history(), s.total_faces(), s.max_faces());
    (s.objects().iter().map(|o| one(o)).collect(), rest)
}

/// Refused through [`Session::apply`] and as JSON, and nothing changed.
fn refused(s: &mut Session, c: Value, kind: &str) -> Value {
    let was = state(s);
    let e = s.apply(super::Command::from_json(&c).unwrap()).unwrap_err();
    assert_eq!(super::error_json(&e)["limit_kind"], kind, "{c}: {e}");
    assert!(state(s) == was, "{c} left something behind");
    let r = run(s, &c);
    assert_eq!(r["error"]["code"], "budget_exceeded", "{c}: {r}");
    assert_eq!(r["error"]["limit_kind"], kind, "{c}: {r}");
    assert!(state(s) == was, "{c} left something behind, as JSON");
    r["error"].clone()
}

fn subdivide(levels: u32) -> Value {
    json!({"op":"subdivide","object":"a","levels":levels})
}

/// Three levels under an array of 300: 2,304,000 faces of a mesh of 7,680.
#[test]
fn an_edit_under_an_array_is_refused() {
    let mut s = ball(json!([array(300)]));
    let e = refused(&mut s, subdivide(3), "object");
    assert_eq!(e["estimated_faces"], 7680 * 300);
    let text = e["message"].as_str().unwrap();
    // What helps, the best first.
    let at: Vec<usize> = [
        "fewer array copies",
        "fewer levels",
        "apply_modifier",
        "raise the limit",
    ]
    .iter()
    .map(|w| text.find(w).unwrap_or_else(|| panic!("{w}: {text}")))
    .collect();
    assert!(at.is_sorted(), "{text}");
    assert!(text.contains("7680 on the mesh itself"), "{text}");
    // A lower count, and it goes.
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"a","modifiers":[array(20)]}),
    );
    let r = ok(&mut s, subdivide(3));
    assert_eq!(r["stats"]["faces"], 7680 * 20);
}

#[test]
fn a_batch_with_a_refused_edit_changes_nothing_after_it() {
    let mut s = ball(json!([array(300)]));
    let r = run(
        &mut s,
        &json!([subdivide(3), {"op":"delete_object","object":"a"}]),
    );
    assert_eq!((&r["ok"], &r["failed_index"]), (&json!(false), &json!(0)));
    assert_eq!(faces(&s, "a"), 128 * 300);
}

/// Edits of every sort, not only those that say how many faces they make.
#[test]
fn every_edit_is_held_to_it() {
    let mut s = ball(json!([array(8)]));
    limit(&mut s, "max_faces", 128 * 8 + 7);
    for c in [
        json!({"op":"extrude","object":"a","faces":[3],"distance":0.1}),
        json!({"op":"inset","object":"a","faces":[3],"thickness":0.01}),
        json!({"op":"triangulate","object":"a"}),
    ] {
        refused(&mut s, c, "object");
    }
    // As large as before, or smaller.
    ok(
        &mut s,
        json!({"op":"transform","object":"a","target":"object","scale":2.0}),
    );
    ok(
        &mut s,
        json!({"op":"delete_faces","object":"a","faces":[3]}),
    );
}

/// An object that is over already (the limit was lowered) can do all that
/// makes it no larger, and its replies are whole.
#[test]
fn an_object_over_the_limit_can_shrink() {
    let mut s = ball(json!([{"type":"smooth"}, array(8)]));
    limit(&mut s, "max_faces", 500);
    let r = ok(
        &mut s,
        json!({"op":"delete_faces","object":"a","faces":[3]}),
    );
    assert_eq!(r["stats"]["faces"], 127 * 8);
    let r = ok(
        &mut s,
        json!({"op":"remove_modifier","object":"a","index":0}),
    );
    assert_eq!(r["stats"]["faces"], 127 * 8);
    assert_eq!(r["modifiers"]["stages"].as_array().unwrap().len(), 1);
    refused(&mut s, subdivide(1), "object");
    // A copy has no modifiers.
    ok(&mut s, json!({"op":"duplicate","object":"a","name":"b"}));
    assert_eq!(faces(&s, "b"), 127);
    ok(
        &mut s,
        json!({"op":"delete_faces","object":"a","faces":[4,5,6]}),
    );
    assert_eq!(faces(&s, "a"), 124 * 8);
}

/// The history only goes back to what was accepted, whatever the limit is now.
#[test]
fn steps_back_and_forth_are_never_refused_for_it() {
    let mut s = ball(json!([array(8)]));
    ok(&mut s, json!({"op":"checkpoint","name":"small"}));
    ok(&mut s, subdivide(1));
    ok(&mut s, json!({"op":"checkpoint","name":"cp"}));
    ok(&mut s, json!({"op":"undo"}));
    limit(&mut s, "max_faces", 600);
    limit(&mut s, "max_total_faces", 700);
    for c in [
        json!({"op":"redo"}),
        json!({"op":"undo"}),
        json!({"op":"restore","name":"cp"}),
    ] {
        ok(&mut s, c);
    }
    assert_eq!(faces(&s, "a"), 480 * 8);
}

#[test]
fn growth_under_modifiers_counts_in_the_session_total() {
    let mut s = ball(json!([array(8)]));
    limit(&mut s, "max_total_faces", 3000);
    let e = refused(&mut s, subdivide(1), "total");
    assert_eq!(e["estimated_faces"], 480 * 8);
    // Over already: what makes it no larger still runs.
    limit(&mut s, "max_total_faces", 500);
    ok(
        &mut s,
        json!({"op":"delete_faces","object":"a","faces":[3]}),
    );
}

/// `apply_modifier` leaves the other entries on a larger mesh; both arrays
/// make as much as before, a subdivide beside them does not.
#[test]
fn applying_one_of_several_is_no_growth() {
    let mut s = ball(json!([array(8), array(4)]));
    limit(&mut s, "max_faces", 1000);
    let r = ok(
        &mut s,
        json!({"op":"apply_modifier","object":"a","index":1}),
    );
    assert_eq!(r["stats"]["faces"], 128 * 32);
    assert_eq!(faces(&s, "a"), 128 * 32);
}

/// A stage that reads an operand holds its stack to the limit: over it, the
/// other stages are skipped. Without it nothing would.
#[cfg(feature = "boolean")]
#[test]
fn taking_off_what_held_a_stack_back_is_refused() {
    let mut s = ball(json!([array(8)]));
    for c in [
        json!({"op":"create_primitive","kind":"cube","name":"c","size":0.1}),
        json!({"op":"add_modifier","object":"a","index":0,"modifier":{"type":"shrinkwrap","target":"c","mode":"nearest"}}),
    ] {
        ok(&mut s, c);
    }
    limit(&mut s, "max_faces", 2000);
    ok(&mut s, subdivide(1));
    assert_eq!(faces(&s, "a"), 480);
    refused(
        &mut s,
        json!({"op":"remove_modifier","object":"a","index":0}),
        "object",
    );
    ok(
        &mut s,
        json!({"op":"remove_modifier","object":"a","index":1}),
    );
}

/// What a stack makes is never more than what it is taken for, also where
/// one stage leaves other faces than the next was counted from.
#[test]
fn stacks_are_not_larger_than_predicted() {
    let sub = |l: u32| json!({"type":"subdivide","levels":l});
    let bevel = json!({"type":"bevel","width":0.001});
    let smooth = |n: u32| json!({"type":"bevel","width":0.001,"segments":n});
    let wire = json!({"type":"wireframe","thickness":0.001});
    let stacks = [
        json!([sub(1), sub(1), sub(1)]),
        json!([sub(2), array(3), sub(1)]),
        json!([sub(1), bevel, sub(1)]),
        json!([bevel, bevel, sub(1)]),
        json!([sub(1), wire]),
        json!([wire, sub(1), sub(1)]),
        json!([sub(1), wire, bevel]),
        json!([smooth(3), sub(1)]),
        json!([smooth(5), sub(2)]),
        json!([sub(1), smooth(8)]),
        json!([sub(1), smooth(7), sub(1)]),
        json!([{"type":"solidify","thickness":0.01}, sub(1), sub(1)]),
    ];
    for kind in ["ico_sphere", "cube", "uv_sphere", "cylinder"] {
        for st in &stacks {
            let mut s = Session::new();
            limit(&mut s, "max_faces", 10_000_000);
            limit(&mut s, "max_total_faces", 10_000_000);
            let mut c = json!({"op":"create_primitive","kind":kind,"name":"a"});
            if kind == "ico_sphere" {
                c["subdivisions"] = json!(1);
            }
            ok(&mut s, c);
            let set = json!({"op":"set_modifiers","object":"a","modifiers":st});
            let most = s
                .predict_faces(&super::Command::from_json(&set).unwrap())
                .unwrap();
            let r = ok(&mut s, set);
            let n = faces(&s, "a") as u64;
            assert!(n <= most, "{kind} {st}: {n} of {most}; {}", r["warnings"]);
            println!("{kind} {st}: {n} of {most}");
        }
    }
}

/// A bevel that finds no edge leaves the triangles as they are: no more is
/// counted for the next stage than 0.7.1 did.
#[test]
fn a_bevel_of_few_edges_does_not_make_quads() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"ico_sphere","name":"a","subdivisions":3}),
    );
    limit(&mut s, "max_faces", 320 * 3);
    for n in [1, 6] {
        let bevel = json!({"type":"bevel","width":0.001,"segments":n,"angle_deg":170});
        ok(
            &mut s,
            json!({"op":"set_modifiers","object":"a","modifiers":[bevel, {"type":"subdivide","levels":1}]}),
        );
        assert_eq!(faces(&s, "a"), 960);
    }
}

/// The commands of 0.7.1 run as they did.
#[cfg(feature = "replay-060")]
#[test]
fn old_logs_run_as_they_did() {
    let mut s = Session::new();
    s.set_replay_070(true);
    limit(&mut s, "max_faces", 5000);
    for c in [
        json!({"op":"create_primitive","kind":"uv_sphere","name":"a"}),
        json!({"op":"set_modifiers","object":"a","modifiers":[array(20)]}),
        subdivide(1),
    ] {
        ok(&mut s, c);
    }
    assert_eq!(faces(&s, "a"), 480 * 20);
    s.set_replay_070(false);
    refused(&mut s, subdivide(1), "object");
    ok(
        &mut s,
        json!({"op":"delete_faces","object":"a","faces":[3]}),
    );
}
