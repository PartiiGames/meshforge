//! An edit of a mesh under modifiers must not take the whole stack over
//! `max_faces` or `max_total_faces` ([`Session::check_bases`]).

use super::Session;
use crate::modifiers::{ModifierEntry, ModifierStack};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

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

/// Stacks where a stage gets another kind of mesh than the base: more sharp
/// edges, quads for triangles, borders closed.
fn mixed() -> Vec<Value> {
    let sub = |l: u32| json!({"type":"subdivide","levels":l});
    let bevel = |n: u32| json!({"type":"bevel","width":0.001,"segments":n});
    let sharp = |n: u32| json!({"type":"bevel","width":0.001,"segments":n,"angle_deg":30});
    let wire = json!({"type":"wireframe","thickness":0.01});
    let solid = json!({"type":"solidify","thickness":0.01});
    let wave = json!({"type":"wave","height":0.5,"width":0.2,"narrowness":4.0});
    let mut all = vec![
        json!([sub(1), sub(1), sub(1)]),
        json!([sub(2), array(3), sub(1)]),
        json!([sub(1), bevel(1), sub(1)]),
        json!([bevel(1), bevel(1), sub(1)]),
        json!([bevel(2), bevel(2)]),
        json!([sub(1), wire]),
        json!([wire, sub(1), sub(1)]),
        json!([sub(1), wire, bevel(1)]),
        json!([bevel(3), sub(1)]),
        json!([sub(1), bevel(8)]),
        json!([sub(1), bevel(7), sub(1)]),
        json!([solid, sub(1), sub(1)]),
    ];
    for first in [&solid, &wire, &wave] {
        for n in [1, 2, 5] {
            all.push(json!([first, sharp(n)]));
            all.push(json!([first, sharp(n), array(3)]));
        }
    }
    all
}

/// The objects to put them on: closed and open, of triangles, quads and
/// larger faces, and loose quads.
fn cages() -> Vec<Session> {
    let make = |c: Value| {
        let mut s = Session::new();
        limit(&mut s, "max_faces", 10_000_000);
        limit(&mut s, "max_total_faces", 40_000_000);
        ok(&mut s, c);
        s
    };
    let ico = json!({"op":"create_primitive","kind":"ico_sphere","name":"a","subdivisions":1});
    let cube = json!({"op":"create_primitive","kind":"cube","name":"a"});
    let ball =
        json!({"op":"create_primitive","kind":"uv_sphere","name":"a","segments":8,"rings":4});
    let can = json!({"op":"create_primitive","kind":"cylinder","name":"a","segments":8});
    let grid = |n: u32| json!({"op":"create_primitive","kind":"grid","name":"a","nx":n,"ny":n});
    let mut loose = make(grid(1));
    ok(
        &mut loose,
        json!({"op":"array","object":"a","count":9,"offset":[3,0,0]}),
    );
    let mut all = vec![loose];
    all.extend([grid(1), grid(6), ico, cube, ball, can].map(make));
    all
}

/// Radial waves so narrow that a fine flat grid gets sharp edges all over.
fn steep() -> Value {
    json!({"type":"wave","height":1.0,"width":0.03,"narrowness":60.0,"time":100.0})
}

/// A stage that only moves vertices, and one after it that depends on angles
/// or positions, or just on the mesh.
fn moved() -> Vec<Value> {
    let bevel = |n: u32| json!({"type":"bevel","width":0.001,"segments":n,"angle_deg":30});
    let mut all = Vec::new();
    for m in [
        steep(),
        json!({"type":"wave","height":0.5,"width":0.2,"narrowness":4.0}),
        json!({"type":"smooth","factor":1.0,"repeat":3}),
        json!({"type":"cast","factor":1.0}),
        json!({"type":"simple_deform","mode":"twist","axis":"z","angle_deg":180}),
        json!({"type":"simple_deform","mode":"bend","axis":"z","angle_deg":170}),
        json!({"type":"lattice","resolution":[3,3,3],"points":[{"index":[1,1,1],"offset":[0,0,2]}]}),
    ] {
        for d in [
            bevel(1),
            bevel(4),
            bevel(8),
            json!({"type":"bevel","width":0.001,"segments":3}),
            json!({"type":"weld","distance":0.05}),
            json!({"type":"merge","distance":0.05}),
            json!({"type":"mirror","axis":"x"}),
            json!({"type":"wireframe","thickness":0.01}),
            json!({"type":"solidify","thickness":0.01}),
        ] {
            all.push(json!([m, d, bevel(2)]));
        }
        all.push(json!([m, m, bevel(8)]));
    }
    // (Once, and nothing after it: it makes most of all the faces here.)
    all.push(json!([steep(), bevel(64)]));
    all
}

/// Builds `st` as a command does ([`ModifierStack::faces_within`]), without a
/// limit: each stage's faces, foreseen and made. The same whatever was built
/// before. And whether it ran: a later stage may fail on what a deform left
/// (printed), and passes its input through then.
fn foreseen(base: &crate::Mesh, st: &Value) -> Vec<(u64, u64, bool)> {
    let entries: Vec<ModifierEntry> =
        serde_json::from_value(st.clone()).unwrap_or_else(|e| panic!("{st}: {e}"));
    let ask = |s: &ModifierStack| {
        assert!(s.faces_within(1, base, u64::MAX).is_ok());
        s.foreseen_and_made(base)
    };
    let fresh = ModifierStack::from_entries(entries.clone());
    let all = ask(&fresh);
    for k in 1..=entries.len() {
        let s = ModifierStack::from_entries(entries.clone());
        // (Whole meshes of the first stages in the cache.)
        s.evaluate_until(base, k);
        assert_eq!(ask(&s), all, "{st} with the first {k} built");
    }
    let stages = fresh.evaluate(base).stages;
    let deformed = moved().contains(st);
    let mut out = Vec::new();
    for (k, ((f, n), x)) in all.into_iter().zip(&stages).enumerate() {
        if let Some(e) = &x.error {
            let what = format!("{} faces, {st}, stage {k}: {e}", base.num_faces());
            assert!(k > 0 && deformed, "{what}");
            println!("failed: {what}");
        }
        out.push((f.unwrap(), n, x.error.is_none()));
    }
    assert_eq!(out.len(), entries.len());
    out
}

/// The guard for the memory holds: no stage makes more than it is taken for
/// from its real input, also when stages before it only moved the vertices.
/// And it is not much too high, or it would refuse what fits.
#[test]
fn no_stage_makes_more_than_foreseen() {
    let mut worst = BTreeMap::<String, (f64, String)>::new();
    // The second stages of `moved` that did their work on some shape.
    let mut worked = BTreeSet::new();
    for s in cages() {
        let base = &s.object("a").unwrap().mesh;
        for st in mixed().into_iter().chain(moved()) {
            let stages = foreseen(base, &st);
            // (A weld or merge need not find anything to join.)
            let joins = ["weld", "merge"].iter().any(|t| st[1]["type"] == *t);
            if stages.len() > 1 && stages[1].2 && (joins || stages[1].1 != stages[0].1) {
                worked.insert(st[1].to_string());
            }
            for (k, (most, n, _)) in stages.into_iter().enumerate() {
                let what = format!("{} faces, {st}, stage {k}: {n} of {most}", base.num_faces());
                assert!(n <= most, "{what}");
                let r = most as f64 / n.max(1) as f64;
                let w = worst
                    .entry(st[k]["type"].to_string())
                    .or_insert((0.0, String::new()));
                if r > w.0 {
                    *w = (r, what);
                }
            }
        }
    }
    // (Not those that move vertices themselves.)
    let moves: BTreeSet<String> = moved().iter().map(|st| st[0].to_string()).collect();
    for st in moved() {
        let kind = st[1].to_string();
        assert!(
            moves.contains(&kind) || worked.contains(&kind),
            "{kind} did nothing on any shape"
        );
    }
    for (kind, (r, what)) in &worst {
        println!("highest for {kind}: {r:.2} times, {what}");
        // (What a weld or merge will take away, nobody knows beforehand.)
        assert!(
            *r <= 4.0 || kind.contains("weld") || kind.contains("merge"),
            "{what}"
        );
    }
}

/// Along a rim the bevelled edges pass straight through each vertex: no patch.
#[test]
fn a_bevelled_rim_is_foreseen_to_the_face() {
    let can = |n: u32| json!({"op":"create_primitive","kind":"cylinder","name":"a","segments":n});
    let bevel = |n: u32| json!([{"type":"bevel","width":0.001,"segments":n,"angle_deg":30}]);
    for sides in [32, 100] {
        for segments in [4u64, 8, 64] {
            let mut s = Session::new();
            ok(&mut s, can(sides));
            let made = u64::from(sides) * (1 + 2 * segments) + 2;
            let st = bevel(segments as u32);
            let mesh = |s: &Session| s.object("a").unwrap().mesh.clone();
            assert_eq!(foreseen(&mesh(&s), &st), [(made, made, true)]);
            // Caps of triangles: more edges end at the rim than are told apart.
            ok(&mut s, json!({"op":"triangulate","object":"a"}));
            let (most, n, _) = foreseen(&mesh(&s), &st)[0];
            println!("triangulated, {sides} sides, {segments} segments: {n} of {most}");
            assert!(n <= most && most <= 2 * n);
        }
    }
    // 163,800 faces, which fit.
    let mut s = Session::new();
    for c in [
        can(32),
        json!({"op":"set_modifiers","object":"a","modifiers":bevel(8)}),
        json!({"op":"array","object":"a","count":300,"offset":[2,0,0]}),
    ] {
        ok(&mut s, c);
    }
    assert_eq!(s.total_faces(), 163_800);
}

/// The same answer to a command whatever was looked at before it, through
/// [`Session::apply`] and as JSON: a bevel after a wave finds the edges the
/// wave made, not those of the flat grid.
#[test]
fn a_stage_after_moved_vertices_is_foreseen_from_where_they_are() {
    let bevel = |n: u32| {
        let m = json!({"type":"bevel","width":0.0001,"segments":n,"angle_deg":30});
        json!({"op":"add_modifier","object":"a","modifier":m})
    };
    let mut answers = BTreeSet::new();
    for k in 0..16 {
        let [json, checkpoint, look, two] = [k & 1, k & 2, k & 4, k & 8].map(|x| x > 0);
        let mut s = Session::new();
        let mut run = |c: Value| {
            if json {
                return serde_json::from_str::<Value>(&s.apply_json(&c.to_string())).unwrap();
            }
            match s.apply(super::Command::from_json(&c).unwrap()) {
                // (By way of text, as the other: reading a number back can
                // change its last digit.)
                Ok(r) => serde_json::from_str(&json!({"ok":true,"result":r}).to_string()).unwrap(),
                Err(e) => json!({"ok":false,"error":super::error_json(&e)}),
            }
        };
        for c in [
            Some(json!({"op":"create_primitive","kind":"grid","name":"a","nx":30,"ny":30})),
            Some(json!({"op":"set_modifiers","object":"a","modifiers":[steep()]})),
            two.then(|| json!({"op":"add_modifier","object":"a","modifier":{"type":"cast","factor":0.0}})),
            checkpoint.then(|| json!({"op":"checkpoint","name":"cp"})),
            look.then(|| json!({"op":"query","object":"a"})),
        ]
        .into_iter()
        .flatten()
        {
            let r = run(c);
            assert_eq!(r["ok"], true, "{r}");
        }
        let e = run(bevel(64))["error"].clone();
        assert_eq!(e["code"], "budget_exceeded", "{k}: {e}");
        let r = run(bevel(2));
        assert_eq!(r["ok"], true, "{k}: {r}");
        answers.insert(format!(
            "{} {} {}",
            e["estimated_faces"], e["limit_kind"], r["result"]["stats"]
        ));
        // More than the build cap: it was foreseen, not built and counted.
        assert!(e["estimated_faces"].as_u64().unwrap() > 800_000, "{e}");
    }
    assert_eq!(answers.len(), 1, "{answers:?}");
}

/// `apply_modifier` for one entry goes by the faces it makes, as `all` does.
#[test]
fn applying_one_entry_goes_by_the_real_count() {
    let grid = json!({"op":"create_primitive","kind":"grid","name":"a","nx":110,"ny":110});
    let set = json!({"op":"set_modifiers","object":"a","modifiers":[{"type":"bevel","width":0.001,"segments":2}]});
    for how in [json!({"index":0}), json!({"all":true})] {
        let mut c = json!({"op":"apply_modifier","object":"a"});
        for (k, v) in how.as_object().unwrap() {
            c[k] = v.clone();
        }
        let mut s = Session::new();
        ok(&mut s, grid.clone());
        ok(&mut s, set.clone());
        let n = faces(&s, "a") as u64;
        limit(&mut s, "max_faces", n - 1);
        let e = refused(&mut s, c.clone(), "object");
        assert_eq!(
            (&e["estimated_faces"], &e["field"]),
            (&json!(n), &json!("modifier")),
            "{e}"
        );
        limit(&mut s, "max_faces", 200_000);
        limit(&mut s, "max_total_faces", n);
        ok(&mut s, c);
        assert_eq!(s.object("a").unwrap().mesh.num_faces() as u64, n);
    }
}

/// The real number of faces decides, to the face: also of a stack whose
/// later stages find more edges than the mesh has.
#[test]
fn the_real_count_decides() {
    for mut s in cages() {
        let edit = json!({"op":"extrude","object":"a","faces":[0],"distance":0.1});
        for st in mixed() {
            let set = json!({"op":"set_modifiers","object":"a","modifiers":st});
            ok(&mut s, set.clone());
            let first = faces(&s, "a") as u64;
            if first == s.object("a").unwrap().mesh.num_faces() as u64 {
                continue;
            }
            ok(&mut s, edit.clone());
            let second = faces(&s, "a") as u64;
            ok(&mut s, json!({"op":"undo","steps":2}));
            assert!(second > first, "{st}");
            limit(&mut s, "max_faces", first - 1);
            let e = refused(&mut s, set.clone(), "object");
            assert_eq!(e["field"], "modifier", "{e}");
            limit(&mut s, "max_faces", first);
            ok(&mut s, set);
            limit(&mut s, "max_faces", second - 1);
            refused(&mut s, edit.clone(), "object");
            limit(&mut s, "max_faces", second);
            ok(&mut s, edit.clone());
            assert_eq!(s.total_faces(), second, "{st}");
            limit(&mut s, "max_faces", 10_000_000);
            ok(&mut s, json!({"op":"undo","steps":2}));
        }
    }
}

/// One quad, 1.7 million faces: the bevel finds the edges solidify made.
#[test]
fn edges_that_an_earlier_stage_made_are_counted() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"a","nx":1,"ny":1}),
    );
    let bevel = json!({"type":"bevel","width":0.001,"segments":16,"angle_deg":30});
    let solid = json!({"type":"solidify","thickness":0.01});
    let set = json!({"op":"set_modifiers","object":"a","modifiers":[solid, bevel, array(1000)]});
    let e = refused(&mut s, set, "object");
    assert!(e["estimated_faces"].as_u64().unwrap() > 1_000_000, "{e}");
    assert!(s.object("a").unwrap().modifiers.cached_meshes().is_empty());
}

/// The parts of an object over the limit come from it: nothing grew.
#[test]
fn an_object_over_the_limit_can_be_taken_apart() {
    let mut s = Session::new();
    for c in [
        json!({"op":"create_primitive","kind":"cube","name":"a"}),
        json!({"op":"array","object":"a","count":3,"offset":[2,0,0]}),
        json!({"op":"set_modifiers","object":"a","modifiers":[array(20)]}),
    ] {
        ok(&mut s, c);
    }
    limit(&mut s, "max_faces", 100);
    limit(&mut s, "max_total_faces", 200);
    let r = ok(&mut s, json!({"op":"separate","object":"a","by":"loose"}));
    assert_eq!(r["created_objects"].as_array().unwrap().len(), 2);
    assert_eq!(s.total_faces(), 360);
}

/// What an old log left counts by the old estimate, and is not built for
/// the total; a command that changes it counts it.
#[cfg(feature = "replay-060")]
#[test]
fn an_object_of_an_old_log_is_not_built_for_the_total() {
    let mut s = Session::new();
    s.set_replay_070(true);
    let bevel = json!({"type":"bevel","width":0.001});
    for c in [
        json!({"op":"create_primitive","kind":"cube","name":"a"}),
        json!({"op":"set_modifiers","object":"a","modifiers":[bevel, array(10)]}),
        json!({"op":"create_primitive","kind":"cube","name":"b"}),
        json!({"op":"set_modifiers","object":"b","modifiers":[array(2)]}),
    ] {
        ok(&mut s, c);
    }
    s.set_replay_070(false);
    let old = s.total_faces() - 12;
    // 6 faces, 12 edges, 8 corners: taken for 42 a copy.
    assert_eq!(old, 420);
    s.object("a").unwrap().modifiers.clear_cache();
    ok(
        &mut s,
        json!({"op":"extrude","object":"b","faces":[0],"distance":0.1}),
    );
    assert_eq!(s.total_faces(), old + 20);
    let a = s.object("a").unwrap();
    assert!(a.modifiers.cached_meshes().is_empty());
    assert_eq!(a.built, None);
    // Looking at it changes nothing.
    assert_eq!(faces(&s, "a"), 260);
    s.preview_buffers("a", false);
    ok(&mut s, json!({"op":"query","object":"a"}));
    assert_eq!(s.total_faces(), old + 20);
    let shift = json!({"op":"transform","object":"a","target":"object","translate":[0,1,0]});
    ok(&mut s, shift);
    assert_eq!(s.total_faces(), 260 + 20);
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(s.total_faces(), old + 20);
    ok(&mut s, json!({"op":"redo"}));
    assert_eq!(s.total_faces(), 260 + 20);
}

/// Adding `decimate` to a stack over the limit can be undone.
#[cfg(feature = "decimate")]
#[test]
fn a_live_stage_on_a_stack_over_the_limit_can_be_undone() {
    let mut s = ball(json!([array(8)]));
    limit(&mut s, "max_faces", 500);
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"a","index":0,"modifier":{"type":"decimate","ratio":0.05}}),
    );
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!((faces(&s, "a"), s.total_faces()), (1024, 1024));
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

/// Bytes of what the stack of each object has built.
fn held(s: &Session) -> Vec<usize> {
    let bytes = super::checkpoints::object_bytes;
    let one = |o: &super::SessionObject| {
        let bare = o.clone();
        bare.modifiers.clear_cache();
        bytes(o) - bytes(&bare)
    };
    s.objects().iter().map(|o| one(o)).collect()
}

/// The error of `c` through [`Session::apply`], where nothing but the session
/// holds the objects (`apply_json` keeps them as they were, to compare).
fn error(s: &mut Session, c: &Value) -> Value {
    let e = s.apply(super::Command::from_json(c).unwrap()).unwrap_err();
    super::error_json(&e)
}

/// A command refused after its stack was built (for the session's total, or
/// for coordinates out of range) leaves nothing of that in the caches, where
/// a stack without modifiers would keep it for good.
#[test]
fn a_refused_command_leaves_nothing_built() {
    let set = |m: Value| json!({"op":"set_modifiers","object":"a","modifiers":m});
    let add = |m: Value| json!({"op":"add_modifier","object":"a","modifier":m});
    let far = json!({"type":"array","count":8,"offset":[2e8,0,0]});
    let select = json!({"op":"select","object":"a","select":{"faces":[1,2]}});
    let shift = json!({"op":"transform","object":"a","target":"object","translate":[1,0,0]});
    for (first, c, kind) in [
        (json!([]), set(json!([array(20)])), "total"),
        (json!([]), add(array(20)), "total"),
        (json!([]), add(far.clone()), ""),
        (json!([{"type":"smooth"}]), add(array(20)), "total"),
        (
            json!([array(2)]),
            set(json!([array(2), array(10)])),
            "total",
        ),
        (
            json!([array(2)]),
            json!({"op":"set_modifier","object":"a","index":0,"modifier":array(20)}),
            "total",
        ),
        (json!([array(2)]), subdivide(1), "total"),
        (json!([array(2)]), set(json!([far])), ""),
    ] {
        for how in ["direct", "json", "batch", "after others"] {
            for checkpoint in [false, true] {
                let start = || {
                    let mut s = ball(first.clone());
                    let most = if kind.is_empty() { 5000 } else { 700 };
                    limit(&mut s, "max_total_faces", most);
                    if checkpoint {
                        ok(&mut s, json!({"op":"checkpoint","name":"cp"}));
                    }
                    faces(&s, "a");
                    s
                };
                let mut s = start();
                // A failed batch keeps what ran before the refused command:
                // the stack on the moved mesh, beside the one from before.
                let was = if how == "after others" {
                    let mut t = start();
                    let r = run(&mut t, &json!([select, shift]));
                    assert_eq!(r["ok"], true, "{r}");
                    held(&t)
                } else {
                    held(&s)
                };
                let e = match how {
                    "direct" => error(&mut s, &c),
                    "json" => run(&mut s, &c)["error"].clone(),
                    "batch" => run(&mut s, &json!([c]))["error"].clone(),
                    _ => run(&mut s, &json!([select, shift, c]))["error"].clone(),
                };
                let what = format!("{first}, {c}, {how}, {checkpoint}: {e}");
                assert!(e["code"].is_string(), "{what}");
                if !kind.is_empty() {
                    assert_eq!(e["limit_kind"], kind, "{what}");
                    let field = match c["op"] == "subdivide" {
                        true => Value::Null,
                        false => json!("modifier"),
                    };
                    assert_eq!(e["field"], field, "{what}");
                }
                let now = held(&s);
                assert!(now[0] <= was[0], "{what}: {was:?} bytes, now {now:?}");
                assert!(first != json!([]) || now == [0], "{what}: {now:?} bytes");
            }
        }
    }
}

/// The same for a stack that reads the object the command changed.
#[cfg(feature = "boolean")]
#[test]
fn a_refused_command_leaves_nothing_built_in_other_stacks() {
    for direct in [true, false] {
        let mut s = ball(json!([]));
        for c in [
            json!({"op":"create_primitive","kind":"cube","name":"h","size":3}),
            json!({"op":"add_modifier","object":"h","modifier":{"type":"boolean","mode":"union","with":"a"}}),
        ] {
            ok(&mut s, c);
        }
        limit(&mut s, "max_total_faces", 1500);
        faces(&s, "a");
        faces(&s, "h");
        let was = held(&s);
        let c = json!({"op":"set_modifiers","object":"a","modifiers":[array(20)]});
        let e = match direct {
            true => error(&mut s, &c),
            false => run(&mut s, &c)["error"].clone(),
        };
        assert_eq!(e["limit_kind"], "total", "{e}");
        let now = held(&s);
        assert!(
            now.iter().zip(&was).all(|(n, w)| n <= w),
            "direct {direct}: {was:?} bytes, now {now:?}"
        );
    }
}

/// `apply_modifier` with `all` builds the stack to count it.
#[test]
fn a_refused_apply_modifier_leaves_nothing_built() {
    let mut s = ball(json!([array(8)]));
    limit(&mut s, "max_faces", 500);
    s.object("a").unwrap().modifiers.clear_cache();
    let c = json!({"op":"apply_modifier","object":"a","all":true});
    let e = error(&mut s, &c);
    assert_eq!(e["estimated_faces"], 1024, "{e}");
    assert_eq!(held(&s), [0]);
}

/// Steps back that are refused leave nothing built in what the undo step or
/// the checkpoint holds: `a`, which a live stack reads there.
#[cfg(all(feature = "boolean", feature = "decimate"))]
#[test]
fn refused_steps_back_leave_nothing_built_in_what_they_hold() {
    let mut s = ball(json!([array(4)]));
    let wrap = json!({"type":"shrinkwrap","target":"a","mode":"nearest"});
    let some: Vec<u32> = (0..100).collect();
    for c in [
        json!({"op":"create_primitive","kind":"uv_sphere","name":"h","radius":3}),
        json!({"op":"set_modifiers","object":"h","modifiers":[wrap, {"type":"decimate","ratio":1.0}]}),
        json!({"op":"checkpoint","name":"cp"}),
        json!({"op":"delete_faces","object":"h","faces":some}),
        json!({"op":"delete_faces","object":"a","faces":[3]}),
    ] {
        ok(&mut s, c);
    }
    let total = s.total_faces();
    limit(&mut s, "max_total_faces", total + 10);
    let clear = |o: &super::SessionObject| o.modifiers.clear_cache();
    let built = |o: &super::SessionObject| !o.modifiers.cached_meshes().is_empty();
    for c in [
        json!({"op":"undo","steps":2}),
        json!({"op":"restore","name":"cp"}),
    ] {
        s.undo
            .iter_mut()
            .flat_map(|e| e.objects_mut())
            .for_each(|o| clear(o));
        s.checkpoint_objects("cp").for_each(|o| clear(o));
        let e = error(&mut s, &c);
        assert_eq!(e["limit_kind"], "total", "{c}: {e}");
        let undo = s.undo.iter_mut().flat_map(|e| e.objects_mut());
        assert_eq!(undo.filter(|o| built(o)).count(), 0, "{c}");
        let cp = s.checkpoint_objects("cp");
        assert_eq!(cp.filter(|o| built(o)).count(), 0, "{c}");
    }
}

/// `decimate` makes triangles of quads: under an array that can be more faces
/// of a smaller model, which is no growth. Under a wireframe, which makes
/// faces of the edges, it can really grow.
#[cfg(feature = "decimate")]
#[test]
fn decimate_is_refused_only_if_the_model_grows() {
    let triangles = |s: &Session| super::mesh_tris(&s.object("a").unwrap().evaluated());
    let decimate = |r: f32| json!({"op":"decimate","object":"a","ratio":r});
    for key in ["max_faces", "max_total_faces"] {
        let mut s = ball(json!([array(8)]));
        let was = (faces(&s, "a"), triangles(&s));
        limit(&mut s, key, 1100);
        ok(&mut s, decimate(0.8));
        let now = (faces(&s, "a"), triangles(&s));
        assert!(
            now.0 > 1100 && now.0 > was.0 && now.1 < was.1,
            "{was:?}, {now:?}"
        );
        // From there it goes on as any object over the limit.
        ok(&mut s, decimate(0.5));
        refused(
            &mut s,
            subdivide(1),
            if key == "max_faces" {
                "object"
            } else {
                "total"
            },
        );

        let mut s = ball(json!([{"type":"wireframe","thickness":0.01}]));
        let was = faces(&s, "a") as u64;
        limit(&mut s, key, was);
        refused(
            &mut s,
            decimate(0.95),
            if key == "max_faces" {
                "object"
            } else {
                "total"
            },
        );
    }
}
