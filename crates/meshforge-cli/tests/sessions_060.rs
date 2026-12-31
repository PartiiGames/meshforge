//! Every session file meshforge 0.6.0 could save must open, and be what it
//! was. `data/sessions-0.6.0` holds files the released 0.6.0 wrote and what
//! it said was in them (`make.py` there makes both); each is opened here with
//! the current program and compared: every object's faces, vertices, tags,
//! seams, sharp marks, modifiers, selection and pose, and all that a GLB of
//! the session holds (UVs, colours, weights, materials per face, images,
//! joints, clips).

mod session_files;

use serde_json::{json, Value};
use session_files::{
    change_all_after_looks, data, expected, open_all, open_all_again, run, tmpdir, Glb,
};

/// Files in the corpus: a lost one must not go unseen.
const CASES: usize = 52;

#[test]
fn sessions_of_060_open_and_are_what_they_were() {
    let bad = open_all("0.6.0", expected("0.6.0", CASES));
    assert!(bad.is_empty(), "{bad}");
}

/// Added to and saved by this version, a file still opens as it was: its old
/// commands keep replaying by the old rules.
#[test]
fn sessions_of_060_open_again_after_this_version_saved_them() {
    let bad = open_all_again("0.6.0", expected("0.6.0", CASES), |_, n| json!(n));
    assert!(bad.is_empty(), "{bad}");
}

#[test]
fn a_look_before_a_change_makes_no_difference() {
    let bad = change_all_after_looks("0.6.0", expected("0.6.0", CASES), |_, n| json!(n));
    assert!(bad.is_empty(), "{bad}");
}

/// The old rules end with the old commands: what is added now follows
/// today's, after another round through the file too.
#[test]
fn commands_added_to_an_old_session_follow_todays_rules() {
    let d = tmpdir("rules");
    for f in [
        "keys_stretch.mfs",
        "asset_limits.mfs",
        "dissolve_border.mfs",
    ] {
        std::fs::copy(data("0.6.0").join(f), d.join(f)).unwrap();
    }
    let apply = |f: &str, cmd: &str| run(&d, &["apply", "--session", f, "-e", cmd]);
    // Its keys turn 'box': 0.6.0 stretched it all the same.
    let stretch = r#"{"op":"transform","object":"box","target":"object","scale":[1,2,1]}"#;
    let e = apply("keys_stretch.mfs", stretch).unwrap_err();
    assert!(e.contains("cannot be stretched or mirrored"), "{e}");
    // A move takes the keys along.
    let slide = r#"{"op":"transform","object":"box","target":"object","translate":[2,0,0]}"#;
    let cmd = r#"{"op":"query"}"#;
    let place = |f: &str| {
        run(&d, &["apply", "--session", f, "-o", "o.glb", "-e", cmd]).unwrap();
        Glb::read(&d.join("o.glb")).d["nodes"][0]["translation"][0].as_f64()
    };
    assert_eq!(place("keys_stretch.mfs"), None);
    apply("keys_stretch.mfs", slide).unwrap();
    assert_eq!(place("keys_stretch.mfs"), Some(2.0));
    // Today's chair, over the 200 faces the file allows.
    let chair = r#"{"op":"asset","kind":"chair","name":"new","center":[9,0,0]}"#;
    let limit = r#"{"op":"set_limits","max_faces":100000,"max_total_faces":100000}"#;
    let e = apply("asset_limits.mfs", chair).unwrap_err();
    assert!(e.contains("200"), "{e}");
    apply("asset_limits.mfs", limit).unwrap();
    apply("asset_limits.mfs", chair).unwrap();
    let info = |f: &str| run(&d, &["info", f]).unwrap()["object_details"].clone();
    let s = info("asset_limits.mfs");
    assert_eq!(s[0]["triangles"], 72);
    assert!(s[3]["triangles"].as_u64().unwrap() > 500, "{s}");
    // A vertex on an open border goes; the file's own dissolve left one.
    let count = || info("dissolve_border.mfs")[0]["vertices"].as_u64().unwrap();
    let n = count();
    apply(
        "dissolve_border.mfs",
        r#"{"op":"dissolve","object":"g","vertices":[3]}"#,
    )
    .unwrap();
    assert_eq!(count(), n - 1);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn log_060_must_be_a_count() {
    let d = tmpdir("count");
    let file = data("0.6.0").join("keys_stretch.mfs");
    let old: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    let open = |n: Value| {
        let mut v = old.clone();
        v["log_060"] = n;
        std::fs::write(d.join("a.mfs"), v.to_string()).unwrap();
        run(&d, &["info", "a.mfs"]).map(|_| ())
    };
    for n in [
        json!(null),
        json!(-1),
        json!("4"),
        json!(2.5),
        json!(4.0),
        json!(true),
        json!([4]),
    ] {
        let e = open(n.clone()).unwrap_err();
        assert!(e.contains("log_060 must be a whole number"), "{n}: {e}");
    }
    // Its four commands are old ones: also said with a larger number, one
    // whose low 32 bits are 0 included.
    for n in [json!(4), json!(5), json!(1u64 << 32), json!(u64::MAX)] {
        open(n.clone()).unwrap_or_else(|e| panic!("{n}: {e}"));
    }
    // The stretch as today's command.
    let e = open(json!(3)).unwrap_err();
    assert!(e.contains("cannot be stretched or mirrored"), "{e}");
    let _ = std::fs::remove_dir_all(&d);
}
