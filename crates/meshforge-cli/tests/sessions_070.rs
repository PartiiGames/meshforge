//! The same promise as in `sessions_060.rs` for the files meshforge 0.7.0
//! saved: `data/sessions-0.7.0` (`make.py` there makes them) covers what
//! 0.7.0 added or changed, and files of 0.6.0 that it went on with.
//! `data/sessions-0.7.1` has some that 0.7.1 saved, whose rules are the same.

mod session_files;

use serde_json::{json, Value};
use session_files::{
    ask, change_all_after_looks, compare, data, expected, holds, open_all, open_all_again, run,
    run_with, tmpdir, THREADS,
};
use std::path::Path;

/// Files in the corpus.
const CASES: usize = 57;
/// Files that 0.7.1 saved.
const CASES_071: usize = 18;
/// The one of them that shows another model today.
const KEPT: &str = "lined_kept";
/// The one of them where this version says more: its boolean leaves holes.
const HOLES: &str = "lined_bar";

#[test]
fn sessions_of_070_open_and_are_what_they_were() {
    let bad = open_all("0.7.0", expected("0.7.0", CASES));
    assert!(bad.is_empty(), "{bad}");
}

/// Added to and saved by this version: `log_060` stays what 0.7.0 wrote, how
/// many of the commands 0.6.0 ran.
#[test]
fn sessions_of_070_open_again_after_this_version_saved_them() {
    let bad = open_all_again("0.7.0", expected("0.7.0", CASES), |log_060, _| {
        assert!(log_060.is_u64(), "0.7.0 always wrote it");
        log_060.clone()
    });
    assert!(bad.is_empty(), "{bad}");
}

#[test]
fn a_look_before_a_change_makes_no_difference() {
    let cases = expected("0.7.1", CASES_071);
    let bad = change_all_after_looks("0.7.1", cases, |log_060, _| log_060.clone());
    assert!(bad.is_empty(), "{bad}");
}

/// Seams and sharp edges on a part that was turned, and turned back; faces
/// that 0.7.1 split into triangles one of which was reversed, those that touch
/// themselves too, however many threads there are; commands of 0.7.1 that no
/// older file has; a cloth that is refused today; and edits that took a
/// modifier stack over `max_faces`.
#[test]
fn sessions_of_071_open_and_are_what_they_were() {
    let cases = || {
        let mut all = expected("0.7.1", CASES_071);
        all.retain(|c| c.0 != KEPT && c.0 != HOLES);
        all
    };
    for n in [1, 4, 0] {
        THREADS.store(n, std::sync::atomic::Ordering::Relaxed);
        let bad = open_all("0.7.1", cases());
        assert!(bad.is_empty(), "{n} threads: {bad}");
    }
    let bad = open_all_again("0.7.1", cases(), |log_060, _| log_060.clone());
    assert!(bad.is_empty(), "{bad}");
}

/// A new command has the limit on parts that lie in each other, also in a
/// file whose old command had none, and changes nothing.
#[test]
fn a_heap_of_cloth_is_refused_from_this_version_on() {
    let d = tmpdir("heap");
    let f = "cloth_heap.mfs";
    std::fs::copy(data("0.7.1").join(f), d.join(f)).unwrap();
    let old: Value = serde_json::from_slice(&std::fs::read(d.join(f)).unwrap()).unwrap();
    let last = old["log"].as_array().unwrap().last().unwrap();
    assert_eq!(last["op"], "cloth_simulate");
    let e = run_with(
        &d,
        &["apply", "-", "--session", f],
        &json!([last]).to_string(),
    );
    let e = e.unwrap_err();
    assert!(e.contains("parts of the cloth lie in each other"), "{e}");
    let now: Value = serde_json::from_slice(&std::fs::read(d.join(f)).unwrap()).unwrap();
    assert_eq!(now["log"], old["log"]);
    let _ = std::fs::remove_dir_all(&d);
}

/// Up to 0.7.1 turning a part and turning it back lost the marks on its
/// border. The commands in such a file still do, new ones keep the marks.
#[test]
fn turned_parts_keep_their_marks_from_this_version_on() {
    let d = tmpdir("marks");
    let f = "turned_marks.mfs";
    std::fs::copy(data("0.7.1").join(f), d.join(f)).unwrap();
    let read =
        |f: &str| -> Value { serde_json::from_slice(&std::fs::read(d.join(f)).unwrap()).unwrap() };
    // How many seams and sharp edges each object has.
    let marks = |f: &str, objects: &[&str]| -> Vec<[usize; 2]> {
        let q = |n: &&str| json!({"op": "query", "object": n, "include": ["seams", "shading"]});
        let mut cmds = vec![json!({"op": "query"})];
        cmds.extend(objects.iter().map(q));
        let r = ask(&d, f, &cmds).unwrap();
        let n = |v: &Value| v["edges"].as_array().map_or(0, Vec::len);
        (r[1..].iter())
            .map(|x| [n(&x["query"]["seams"]), n(&x["query"]["shading"])])
            .collect()
    };
    let names = ["seam", "both", "cut", "sharp"];
    assert_eq!(marks(f, &names), [[0, 0]; 4]);
    let log = read(f)["log"].as_array().unwrap().clone();
    // The same commands today: one edge again, or both halves of the cut one.
    let apply = |f: &str, c: Vec<Value>| {
        run_with(&d, &["apply", "-", "--session", f], &json!(c).to_string()).unwrap()
    };
    apply("new.mfs", log.clone());
    assert_eq!(marks("new.mfs", &names), [[1, 0], [1, 1], [2, 2], [0, 1]]);
    // And in the old file, whose own commands keep their rule.
    let mut again: Vec<Value> = (log.iter())
        .filter(|c| c["name"] == "both" || c["object"] == "both")
        .cloned()
        .collect();
    for c in &mut again {
        let key = if c["name"] == "both" {
            "name"
        } else {
            "object"
        };
        c[key] = json!("late");
    }
    assert_eq!(again.len(), 6);
    apply(f, again);
    assert_eq!(read(f)["log_070"], json!(log.len()));
    let all = ["seam", "both", "cut", "sharp", "late"];
    assert_eq!(marks(f, &all), [[0, 0], [0, 0], [0, 0], [0, 0], [1, 1]]);
    let _ = std::fs::remove_dir_all(&d);
}

/// The commands of those files entered anew: closed, with the right area and
/// volume, also what modifiers still on an object give.
#[test]
fn faces_with_corners_in_line_are_split_right_from_this_version_on() {
    let d = tmpdir("lined");
    let log = |case: &str| -> Vec<Value> {
        let raw = std::fs::read(data("0.7.1").join(format!("{case}.mfs"))).unwrap();
        let v: Value = serde_json::from_slice(&raw).unwrap();
        v["log"].as_array().unwrap().clone()
    };
    let near = |v: &Value, want: f64| (v.as_f64().unwrap() - want).abs() < 1e-4;
    let look = |file: &str, names: &[&str]| -> Vec<Value> {
        let q = |n: &&str| json!({"op": "query", "object": n, "include": ["volume"]});
        let mut cmds = vec![json!({"op": "query"})];
        cmds.extend(names.iter().map(q));
        let r = ask(&d, file, &cmds).unwrap();
        r[1..].iter().map(|x| x["query"].clone()).collect()
    };
    let apply = |f: &str, c: &[Value]| {
        run_with(&d, &["apply", "-", "--session", f], &json!(c).to_string()).unwrap()
    };
    // The prism, and with a corner of a cube cut out of its lid.
    let (whole, cut) = ((5.28, 21.36), (5.28 - 0.032, 21.36 + 4.0 * 0.4 * 0.2));
    for (case, names, (volume, area)) in [
        ("lined_triangulate", &["l0", "l4", "e0", "e4"][..], whole),
        ("lined_boolean", &["l0", "l4"], cut),
        ("lined_decimate", &["l0", "l4"], whole),
        ("lined_modifier", &["l0", "l4"], cut),
    ] {
        let f = format!("{case}.mfs");
        apply(&f, &log(case));
        for (n, q) in names.iter().zip(look(&f, names)) {
            assert_eq!(q["closed"], true, "{case} {n}: {q}");
            // (`decimate` may tilt a side a little.)
            let area = near(&q["area"], area) || case == "lined_decimate";
            assert!(near(&q["volume"], volume) && area, "{case} {n}: {q}");
        }
    }
    // By hand: 2.94 of the prism is in the cube of 2, so `a`, with its modifier,
    // is 8 - 2.94, and `b`, the cube of 3 less `a`, 27 - 5.06.
    let live = log("lined_live");
    let deleted = live.iter().position(|c| c["op"] == "delete_object");
    let (a, b) = (("a", (5.06, 22.6)), ("b", (21.94, 76.6)));
    for (f, commands, objects) in [
        ("live_first.mfs", &live[..deleted.unwrap()], &[a, b][..]),
        ("live_all.mfs", &live[..], &[b]),
    ] {
        apply(f, commands);
        for &(n, (volume, area)) in objects {
            let q = look(f, &[n]).remove(0);
            assert_eq!(q["closed"], true, "{f} {n}: {q}");
            let right = near(&q["volume"], volume) && near(&q["area"], area);
            assert!(right, "{f} {n}: {q}");
        }
    }
    // The old file: what its commands made stays, a modifier that is still on
    // an object follows today's rule once the file is open.
    let mut old = log("lined_live");
    old.truncate(old.iter().position(|c| c["op"] == "delete_object").unwrap());
    let n = old.len();
    let file = |log_070: usize| {
        json!({"format": "meshforge-session", "version": 2, "meshforge": "0.7.1", "max_faces": null,
            "max_total_faces": null, "log_060": 0, "log_070": log_070, "log": old})
    };
    std::fs::write(d.join("old.mfs"), file(n).to_string()).unwrap();
    std::fs::write(d.join("new.mfs"), file(0).to_string()).unwrap();
    let (was, now) = (look("old.mfs", &["b"]), look("new.mfs", &["b"]));
    assert_ne!(was, now);
    for f in ["old.mfs", "new.mfs"] {
        apply(
            f,
            &[json!({"op": "apply_modifier", "object": "a", "all": true})],
        );
    }
    let (a, b) = (look("old.mfs", &["a"]), look("new.mfs", &["a"]));
    assert_eq!(a, b);
    assert_eq!(a[0]["closed"], true);
    assert_eq!(look("old.mfs", &["b"]), was);
    let _ = std::fs::remove_dir_all(&d);
}

/// The same commands on faces whose outline touches itself: entered anew, each
/// of the four kinds makes something else than in the file (which is what it
/// was: `sessions_of_071_open_and_are_what_they_were`), and `triangulate` folds
/// nothing.
#[test]
fn faces_that_touch_themselves_are_split_right_from_this_version_on() {
    let d = tmpdir("touching");
    let f = "touching.mfs";
    std::fs::copy(data("0.7.1").join(f), d.join(f)).unwrap();
    let mut new: Value = serde_json::from_slice(&std::fs::read(d.join(f)).unwrap()).unwrap();
    new["version"] = json!(2);
    new["log_070"] = json!(0);
    std::fs::write(d.join("new.mfs"), new.to_string()).unwrap();
    let all = expected("0.7.1", CASES_071);
    let was = &all.iter().find(|c| c.0 == "touching").unwrap().1;
    let now = holds(&d, "new.mfs", was).unwrap();
    let meshes = |v: &Value| v["glb"]["meshes"].as_array().unwrap().clone();
    let (a, b) = (meshes(was), meshes(&now));
    assert_eq!(a.len(), b.len());
    for kind in ["tri", "cut", "uv", "dec"] {
        let of_kind = a.iter().zip(&b).filter(|(m, _)| {
            let name = m["name"].as_str().unwrap();
            name.starts_with(kind)
        });
        let other: Vec<&Value> = (of_kind.filter(|(m, n)| m != n))
            .map(|(m, _)| &m["name"])
            .collect();
        println!("TOUCHING {kind}: {other:?}");
        assert!(!other.is_empty(), "{kind}: all as in 0.7.1");
    }
    // Lid, bottom and sides of a prism of height 1; a folded lid has more.
    let area = |file: &str, name: &str| -> f64 {
        let q = json!({"op": "query", "object": name, "include": ["volume"]});
        let r = ask(&d, file, &[q.clone(), q]).unwrap();
        r[0]["query"]["area"].as_f64().unwrap()
    };
    let six = 8.0 + 8.0 + 32f64.sqrt();
    let on_sides = 3.0 + 6.0 + 18f64.sqrt();
    let mut folded = 0;
    for (name, want) in (0..6)
        .map(|k| (format!("tri6_{k}"), six))
        .chain([("trisides".to_string(), on_sides)])
    {
        let (old, new) = (area(f, &name), area("new.mfs", &name));
        assert!((new - want).abs() < 1e-4, "{name}: {new}, not {want}");
        folded += usize::from(old > want + 0.1);
    }
    println!("TOUCHING folded in the file: {folded} of 7");
    assert!(folded > 0);
    let _ = std::fs::remove_dir_all(&d);
}

/// Where a file of 0.7.1 shows another model than 0.7.1 did: a face that came
/// out with a reversed triangle, and what a modifier that is still on an object
/// makes of one. What the file holds itself is the same to the bit.
#[test]
fn live_modifiers_and_exports_are_todays() {
    let d = tmpdir("kept");
    let f = "lined_kept.mfs";
    std::fs::copy(data("0.7.1").join(f), d.join(f)).unwrap();
    let mut all = expected("0.7.1", CASES_071);
    all.retain(|c| c.0 == KEPT);
    let was = &all[0].1;
    let now = holds(&d, f, was).unwrap();
    let mut out = Vec::new();
    compare("", was, &now, 1e-12, &mut out);
    let shown = ["/glb/", "/cage_glb/", "/own/a/modifiers/"];
    let shown = |x: &String| shown.iter().any(|s| x.starts_with(s));
    assert!(!out.is_empty() && out.iter().all(shown), "{out:?}");
    println!("KEPT {}", now["own"]["a"]["modifiers"]);
    // The cube less the part of the prism in it.
    let bake = json!([{"op": "apply_modifier", "object": "a", "all": true}]);
    run_with(&d, &["apply", "-", "--session", f], &bake.to_string()).unwrap();
    let ask_a = json!({"op": "query", "object": "a", "include": ["volume"]});
    let r = ask(&d, f, &[ask_a.clone(), ask_a]).unwrap();
    let q = &r[0]["query"];
    assert_eq!(q["closed"], true, "{q}");
    let volume = q["volume"].as_f64().unwrap();
    assert!((volume - (8.0 - 2.94)).abs() < 1e-4, "{q}");
    let _ = std::fs::remove_dir_all(&d);
}

/// A live boolean that leaves holes gives what 0.7.1 gave, to the bit, and now
/// says so: that one warning is all that is new.
#[test]
fn a_live_boolean_with_holes_is_the_same_and_says_so() {
    let d = tmpdir("holes");
    let f = "lined_bar.mfs";
    std::fs::copy(data("0.7.1").join(f), d.join(f)).unwrap();
    let mut all = expected("0.7.1", CASES_071);
    all.retain(|c| c.0 == HOLES);
    let was = &all[0].1;
    let now = holds(&d, f, was).unwrap();
    let mut out = Vec::new();
    compare("", was, &now, 1e-12, &mut out);
    assert_eq!(out, ["/own/a/modifiers/stages/0/warnings: not there then"]);
    let said = &now["own"]["a"]["modifiers"]["stages"][0]["warnings"];
    assert_eq!(said.as_array().map(Vec::len), Some(1), "{said}");
    assert!(said[0].as_str().unwrap().contains("has holes"), "{said}");
    let _ = std::fs::remove_dir_all(&d);
}

/// `meshforge check` says when an outline crosses itself.
#[test]
fn check_warns_of_crossed_outlines() {
    let d = tmpdir("crossed");
    // (0, 0), (1, 1), (1, 0), (0, 1) as one face.
    let bow = json!([{"op": "import_obj", "name": "bow", "data": "diAwIDAgMAp2IDEgMSAwCnYgMSAwIDAKdiAwIDEgMApmIDEgMiAzIDQK"}]);
    let args = ["apply", "-", "--session", "bow.mfs"];
    run_with(&d, &args, &bow.to_string()).unwrap();
    let out = std::process::Command::new(session_files::BIN)
        .args(["check", "bow.mfs"])
        .current_dir(&d)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
    assert!(text.contains("outline that crosses itself"), "{text}");
    let _ = std::fs::remove_dir_all(&d);
}

/// Per object of `file`, the one it is parented to.
fn parents(d: &Path, file: &str) -> Result<Vec<(String, Value)>, String> {
    let info = run(d, &["info", file])?;
    let names: Vec<String> = info["object_details"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["name"].as_str().unwrap().to_string())
        .collect();
    let mut cmds = vec![json!({"op": "query"})];
    cmds.extend(
        (names.iter()).map(|n| json!({"op": "query", "object": n, "include": ["transform"]})),
    );
    let r = ask(d, file, &cmds)?;
    let up = |i: usize| r[i + 1]["query"]["node"]["parent"].clone();
    Ok(names
        .into_iter()
        .enumerate()
        .map(|(i, n)| (n, up(i)))
        .collect())
}

/// Up to 0.7.1 an edit could take the modifiers on a mesh over `max_faces`.
/// Such a file opens; what is added to it is held to the limit, but may
/// make the object smaller.
#[test]
fn stacks_over_the_limit_open_and_cannot_grow() {
    let d = tmpdir("grown");
    let f = "grown_stacks.mfs";
    std::fs::copy(data("0.7.1").join(f), d.join(f)).unwrap();
    let apply =
        |f: &str, c: Value| run_with(&d, &["apply", "-", "--session", f], &json!([c]).to_string());
    let was = std::fs::read(d.join(f)).unwrap();
    let grow = json!({"op": "subdivide", "object": "a", "levels": 1});
    apply(f, grow).unwrap_err();
    assert!(std::fs::read(d.join(f)).unwrap() == was, "it was saved");
    // The extrude that 0.7.1 undid: going back to it is no new edit.
    apply(f, json!({"op": "redo"})).unwrap();
    apply(
        f,
        json!({"op": "delete_faces", "object": "a", "faces": [3]}),
    )
    .unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

/// A file with commands of 0.6.0, of 0.7.0 and of this version: each import
/// in it gives the names its own version gave, however often it is opened.
#[test]
fn each_version_keeps_its_names_in_one_file() {
    let d = tmpdir("names");
    let f = "on_from_060_import.mfs";
    std::fs::copy(data("0.7.0").join(f), d.join(f)).unwrap();
    let read = || -> Value { serde_json::from_slice(&std::fs::read(d.join(f)).unwrap()).unwrap() };
    let old = read();
    let log = old["log"].as_array().unwrap();
    let mut import = log
        .iter()
        .rfind(|c| c["op"] == "import_gltf")
        .unwrap()
        .clone();
    assert_eq!(import["name"], "again");
    import["name"] = json!("new");
    let apply = |c: Value| run_with(&d, &["apply", "-", "--session", f], &json!([c]).to_string());
    apply(import).unwrap();
    // Goes to the object the name says, in the file too.
    apply(json!({"op": "delete_object", "object": "new/right"})).unwrap();
    let now = read();
    assert_eq!(now["log_060"], old["log_060"]);
    assert_eq!(
        (&now["log_070"], &now["version"]),
        (&json!(log.len()), &json!(2))
    );
    let all = parents(&d, f).unwrap();
    let up = |n: &str| all.iter().find(|x| x.0 == n).map(|x| x.1.clone());
    // 0.6.0 had no node tree.
    assert_eq!(up("body"), Some(Value::Null));
    assert_eq!(up("left"), Some(Value::Null));
    // 0.7.0 called `left` `body`, and `body` `body.1`.
    assert_eq!(up("again/left"), None);
    assert_eq!(up("again/body"), Some(Value::Null));
    assert_eq!(up("again/body.1"), Some(json!("again/prop")));
    assert_eq!(up("new/left"), Some(Value::Null));
    assert_eq!(up("new/body"), Some(json!("new/prop")));
    assert_eq!(up("new/right"), None);
    // It is the count that says so.
    let mut all_new = now.clone();
    all_new["log_070"] = now["log_060"].clone();
    std::fs::write(d.join("b.mfs"), all_new.to_string()).unwrap();
    let all = parents(&d, "b.mfs").unwrap();
    assert!(all.iter().any(|x| x.0 == "again/left"), "{all:?}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn format_2_says_what_is_old_and_later_ones_are_refused() {
    let d = tmpdir("format");
    let old = std::fs::read(data("0.7.0").join("ply.mfs")).unwrap();
    let old: Value = serde_json::from_slice(&old).unwrap();
    let n = old["log"].as_array().unwrap().len();
    let open = |change: &dyn Fn(&mut Value)| {
        let mut v = old.clone();
        change(&mut v);
        std::fs::write(d.join("a.mfs"), v.to_string()).unwrap();
        run(&d, &["info", "a.mfs"]).map(|_| ())
    };
    open(&|_| ()).unwrap();
    // (Not a field of format 1.)
    open(&|v| v["log_070"] = json!("x")).unwrap();
    open(&|v| {
        v["version"] = json!(2);
        v["log_070"] = json!(n);
    })
    .unwrap();
    for bad in [json!(null), json!(-1), json!("4"), json!(2.5)] {
        let e = open(&|v| {
            v["version"] = json!(2);
            v["log_070"] = bad.clone();
        });
        let e = e.unwrap_err();
        assert!(e.contains("log_070 must be a whole number"), "{bad}: {e}");
    }
    let e = open(&|v| v["version"] = json!(2)).unwrap_err();
    assert!(e.contains("log_070 must be a whole number"), "{e}");
    let e = open(&|v| {
        v["version"] = json!(3);
        v["meshforge"] = json!("9.1.0");
    });
    let e = e.unwrap_err();
    assert!(
        e.contains("version 3, this meshforge reads 1 to 2")
            && e.contains("open it with meshforge 9.1.0"),
        "{e}"
    );
    for bad in [json!(0), json!("2"), json!(null)] {
        let e = open(&|v| v["version"] = bad.clone()).unwrap_err();
        assert!(e.contains("this meshforge reads 1 to 2"), "{bad}: {e}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// What `info` says of the shape of one object: opens the file anew.
fn shape(d: &Path, file: &str, object: &str) -> Value {
    let info = run(d, &["info", file]).unwrap();
    let all = info["object_details"].as_array().unwrap();
    let o = all.iter().find(|o| o["name"] == object).unwrap();
    json!([o["vertices"], o["triangles"], o["bbox"]])
}

/// An animal of 0.7.0 stays the animal it was, though today's look better:
/// one without a `version` is version 1 in the part of the log that 0.7.0
/// wrote, and that part is not touched. (The shape of version 1 is pinned to
/// the bit in the core: `ops/animal` and `ops/animal_070` in
/// `tests/determinism.rs`.)
#[test]
fn an_animal_of_070_stays_what_it_was() {
    let d = tmpdir("animal");
    let apply = |f: &str, c: Value| {
        run_with(&d, &["apply", "-", "--session", f], &json!([c]).to_string()).unwrap()
    };
    let read =
        |f: &str| -> Value { serde_json::from_slice(&std::fs::read(d.join(f)).unwrap()).unwrap() };
    let glb = |f: &str| {
        let query = r#"{"op":"query"}"#;
        run(&d, &["apply", "--session", f, "-e", query, "-o", "x.glb"]).unwrap();
        std::fs::read(d.join("x.glb")).unwrap()
    };
    let animal = |name: &str| json!({"op": "animal", "name": name, "leg_length": 0.3});
    // Both looks, said outright or as they come today.
    let mut one = animal("rex");
    one["version"] = json!(1);
    apply("one.mfs", one);
    apply("two.mfs", animal("rex"));
    assert_eq!(read("one.mfs")["log"][0]["version"], 1);
    assert_eq!(read("two.mfs")["log"][0]["version"], 2);
    let (old, new) = (shape(&d, "one.mfs", "rex"), shape(&d, "two.mfs", "rex"));
    assert_ne!(old, new);
    let old_glb = glb("one.mfs");
    for version in [None, Some(Value::Null), Some(json!(1))] {
        let mut c = animal("rex");
        if let Some(v) = version {
            c["version"] = v;
        }
        let f = "old.mfs";
        // As 0.7.0 wrote it.
        let file = json!({"format": "meshforge-session", "version": 1, "meshforge": "0.7.0",
            "max_faces": null, "max_total_faces": null, "log_060": 0, "log": [c]});
        std::fs::write(d.join(f), file.to_string()).unwrap();
        assert!(glb(f) == old_glb, "{c} is another animal");
        assert_eq!(read(f)["log"], json!([c]));
        // Gone on with, saved and opened again: the old one keeps its look,
        // the new one has today's.
        apply(f, animal("max"));
        let now = read(f);
        let mut max = animal("max");
        max["version"] = json!(2);
        assert_eq!(now["log"], json!([c, max]));
        assert_eq!((&now["log_070"], &now["version"]), (&json!(1), &json!(2)));
        assert_eq!(
            (shape(&d, f, "rex"), shape(&d, f, "max")),
            (old.clone(), new.clone()),
            "{c}"
        );
        // And once more.
        apply(f, json!({"op": "delete_object", "object": "max"}));
        assert_eq!(read(f)["log"][0], c);
        assert!(glb(f) == old_glb, "{c} changed when saved");
    }
    let _ = std::fs::remove_dir_all(&d);
}
