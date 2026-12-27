//! Command tests for `animal`.

use super::*;
use serde_json::Value;

fn run(s: &mut Session, c: Value) -> Value {
    serde_json::from_str(&s.apply_json(&c.to_string())).unwrap()
}

fn empty(s: &Session) -> bool {
    s.objects().is_empty() && s.skeletons.is_empty() && s.materials.is_empty() && s.actions.is_empty()
}

#[test]
fn animal_makes_a_finished_character_and_undoes() {
    let mut s = Session::new();
    let r = run(&mut s, json!({"op":"animal","species":"fox","leg_length":1.4,"name":"rusty"}));
    assert_eq!(r["ok"], true, "{r}");
    let r = &r["result"];
    assert_eq!(r["created_objects"], json!(["rusty", "rusty_far"]));
    assert!(r["warnings"][0].as_str().unwrap().contains("leg_length"), "{r}");
    let c = &r["creature"];
    assert_eq!(c["roles_version"], "1.0");
    assert_eq!(c["clips"], json!(["idle", "walk"]));
    let (near, far) = (c["triangles"].as_u64().unwrap(), c["far_triangles"].as_u64().unwrap());
    assert!(near <= 10_000 && far <= 2_500 && far * 4 <= near + 4, "{c}");
    let rep = s.creature_report("rusty", &["rusty"]).unwrap();
    assert_eq!(rep["roles"]["ankle.L"], "ankle.L");
    for who in ["humanoid", "modelii"] {
        assert!(!rep["sources"].to_string().contains(who), "{rep}");
    }
    assert!(s.creature_report("rusty_far", &["rusty_far"]).is_none());
    assert!(s.creature_report("nobody", &[]).is_none());
    // A second one gets its own names.
    let r = run(&mut s, json!({"op":"animal","species":"fox","reply":"brief"}));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["result"]["creature"]["clips"].as_array().unwrap().len(), 2, "{r}");
    assert_eq!((s.objects().len(), s.actions.len(), s.skeletons.len()), (4, 4, 2));
    run(&mut s, json!({"op":"undo"}));
    run(&mut s, json!({"op":"undo"}));
    assert!(empty(&s));
    let r = run(&mut s, json!({"op":"redo"}));
    assert_eq!(r["ok"], true, "{r}");
    assert!(s.creature_report("rusty", &["rusty"]).is_some());
}

fn gltf_json(b64: &str) -> (Value, usize) {
    let bytes = crate::io::base64::decode(b64).unwrap();
    let n = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    (serde_json::from_slice(&bytes[20..20 + n]).unwrap(), bytes.len())
}

#[test]
fn animal_glb_is_small_whole_and_keeps_its_roles() {
    let mut s = Session::new();
    let r = run(&mut s, json!({"op":"animal","name":"rex"}));
    assert_eq!(r["ok"], true, "{r}");
    let r = run(&mut s, json!({"op":"export_glb"}));
    let data = r["result"]["glb_base64"].as_str().unwrap().to_string();
    let (g, bytes) = gltf_json(&data);
    assert!(bytes <= 2 << 20, "{bytes} bytes");
    let count = |g: &Value, k: &str| g[k].as_array().map_or(0, |a| a.len());
    // The far version is hidden and stays out.
    assert_eq!(["materials", "meshes", "skins", "images", "animations"].map(|k| count(&g, k)), [1, 1, 1, 1, 2]);
    let roles: Vec<&str> = g["nodes"].as_array().unwrap().iter().filter_map(|n| n["extras"]["role"].as_str()).collect();
    assert!(roles.contains(&"wrist.R") && roles.contains(&"root"), "{roles:?}");
    // So does the far file: skinned, animated, the same joints.
    let r = run(&mut s, json!({"op":"export_glb","objects":["rex_far"],"include_hidden":true}));
    let (f, far_bytes) = gltf_json(r["result"]["glb_base64"].as_str().unwrap());
    assert!(far_bytes <= 2 << 20);
    assert_eq!(["materials", "meshes", "skins", "images", "animations"].map(|k| count(&f, k)), [1, 1, 1, 1, 2]);
    assert_eq!(f["skins"][0]["joints"].as_array().unwrap().len(), g["skins"][0]["joints"].as_array().unwrap().len());

    let mut t = Session::new();
    let r = run(&mut t, json!({"op":"import_gltf","data":data}));
    assert_eq!(r["ok"], true, "{r}");
    let sk = &t.skeletons[0].skeleton;
    assert_eq!(sk.bones.iter().filter(|b| b.role.is_some()).count(), roles.len());
    assert_eq!(sk.bones[sk.find_role("ankle.L").unwrap() as usize].name, "ankle.L");
}

#[test]
fn animal_refuses_silly_inputs_and_leaves_nothing() {
    for (c, field, says) in [
        (json!({"op":"animal","species":"dragon"}), "species", "dog, cat, fox"),
        (json!({"op":"animal","species":"horse"}), "species", "not available yet"),
        (json!({"op":"animal","species":""}), "species", "dog"),
        (json!({"op":"animal","pattern":"plaid"}), "pattern", "stripes"),
        (json!({"op":"animal","ear_shape":"square"}), "ear_shape", "floppy"),
        (json!({"op":"animal","coat":"brown"}), "coat", "#rrggbb"),
        (json!({"op":"animal","coat2":"#ffff"}), "coat2", "#rrggbb"),
        (json!({"op":"animal","eye_color":"\u{e9}\u{e9}\u{e9}"}), "eye_color", "#rrggbb"),
        (json!({"op":"animal","version":7}), "version", "1"),
        (json!({"op":"animal","version":0}), "version", "1"),
    ] {
        let mut s = Session::new();
        let r = run(&mut s, c);
        assert_eq!(r["ok"], false, "{r}");
        assert_eq!(r["error"]["field"], field, "{r}");
        assert!(r["error"].to_string().contains(says), "{r}");
        assert!(empty(&s) && s.images.is_empty());
    }
    for c in [
        json!({"op":"animal","wings":2}),
        json!({"op":"animal","seed":-1}),
        json!({"op":"animal","seed":4294967296u64}),
        json!({"op":"animal","height":"tall"}),
        json!({"op":"animal","leg_length":1e300}),
        json!({"op":"animal","name":""}),
    ] {
        let mut s = Session::new();
        let r = run(&mut s, c.clone());
        assert_eq!(r["ok"], false, "{c}: {r}");
        assert!(empty(&s) && s.images.is_empty(), "{c}");
    }
    // A taken name.
    let mut s = Session::new();
    run(&mut s, json!({"op":"create_primitive","kind":"cube","name":"rex"}));
    assert_eq!(run(&mut s, json!({"op":"animal","name":"rex"}))["ok"], false);
    assert_eq!(s.objects().len(), 1);
}

#[test]
fn animal_budget_refuses_before_building() {
    let mut s = Session::new();
    run(&mut s, json!({"op":"set_limits","max_faces":9000}));
    let r = run(&mut s, json!({"op":"animal"}));
    assert_eq!(r["error"]["code"], "budget_exceeded", "{r}");
    assert!(empty(&s) && s.images.is_empty());
}

/// Clip names of a GLB exported with these fields.
fn clips_of(s: &mut Session, objects: Value) -> Vec<String> {
    let r = run(s, json!({"op":"export_glb","objects":objects,"include_hidden":true}));
    let (g, _) = gltf_json(r["result"]["glb_base64"].as_str().unwrap_or_else(|| panic!("{r}")));
    let list = g["animations"].as_array().cloned().unwrap_or_default();
    list.iter().map(|a| a["name"].as_str().unwrap().to_string()).collect()
}

/// A file with one animal has the clips `idle` and `walk`, whichever animal
/// of the session it is. Several keep the session's own names.
#[test]
fn animal_clips_are_idle_and_walk_in_a_file_of_its_own() {
    let mut s = Session::new();
    for (name, clips) in [("rex", ["idle", "walk"]), ("bo", ["idle.1", "walk.1"])] {
        let r = run(&mut s, json!({"op":"animal","name":name}));
        assert_eq!(r["result"]["creature"]["clips"], json!(clips), "{r}");
    }
    for own in ["rex", "bo", "bo_far"] {
        assert_eq!(clips_of(&mut s, json!([own])), ["idle", "walk"], "{own}");
    }
    assert_eq!(clips_of(&mut s, json!(["bo", "bo_far"])), ["idle", "walk"]);
    assert_eq!(clips_of(&mut s, json!(["rex", "bo"])), ["idle", "walk", "idle.1", "walk.1"]);
    let clips = |file: &[&str]| s.creature_report("bo", file).unwrap()["clips"].clone();
    assert_eq!(clips(&["bo"]), json!(["idle", "walk"]));
    assert_eq!(clips(&["rex", "bo"]), json!(["idle.1", "walk.1"]));
}

/// A name another clip of the file has is not taken from it, and files
/// without an animal keep every name.
#[test]
fn animal_clips_do_not_take_anothers_name() {
    let mut s = Session::new();
    run(&mut s, json!({"op":"create_primitive","kind":"cube","name":"ball"}));
    let r = run(&mut s, json!({"op":"keyframe","action":"walk","object":"ball","frame":0,"transform":{"translation":[0,0,0]}}));
    assert_eq!(r["ok"], true, "{r}");
    run(&mut s, json!({"op":"keyframe","action":"walk","object":"ball","frame":24,"transform":{"translation":[1,0,0]}}));
    let r = run(&mut s, json!({"op":"animal","name":"rex"}));
    assert_eq!(r["result"]["creature"]["clips"], json!(["idle", "walk.1"]), "{r}");
    assert_eq!(clips_of(&mut s, json!(["rex"])), ["idle", "walk"]);
    assert_eq!(clips_of(&mut s, json!(["ball"])), ["walk"]);
    let mut all = clips_of(&mut s, json!(["ball", "rex"]));
    all.sort();
    assert_eq!(all, ["idle", "walk", "walk.1"]);
}

/// Moving or scaling an animal leaves the rest of it behind: that is said,
/// with the field that does it right.
#[test]
fn animal_transform_warns() {
    let mut s = Session::new();
    run(&mut s, json!({"op":"animal","name":"rex"}));
    let warns = |s: &mut Session, c: Value| {
        let r = run(s, c);
        assert_eq!(r["ok"], true, "{r}");
        r["result"]["warnings"].to_string()
    };
    for c in [
        json!({"op":"transform","object":"rex","target":"object","scale":2}),
        json!({"op":"transform","object":"rex","translate":[1,0,0]}),
    ] {
        let w = warns(&mut s, c);
        assert!(w.contains("is an animal") && w.contains("height") && w.contains("rex_far"), "{w}");
    }
    let w = warns(&mut s, json!({"op":"transform","object":"rex","target":"object","translate":[0,0,0]}));
    assert!(!w.contains("is an animal"), "nothing moved: {w}");
    let w = warns(&mut s, json!({"op":"transform","object":"rex","vertices":[0],"translate":[0,0.001,0]}));
    assert!(!w.contains("is an animal"), "one corner: {w}");
    run(&mut s, json!({"op":"create_primitive","kind":"cube","name":"box"}));
    let w = warns(&mut s, json!({"op":"transform","object":"box","target":"object","scale":2}));
    assert!(!w.contains("is an animal"), "{w}");
}

/// The schema says the range each number is clamped to.
#[test]
fn animal_schema_ranges_are_the_clamps() {
    let spec = schema::op_spec("animal").unwrap();
    let numbers: Vec<_> = spec.fields.iter().filter(|f| f.ty == "number").collect();
    assert_eq!(numbers.len(), 13);
    for f in numbers {
        let r = f.range.unwrap_or_else(|| panic!("{} has no range", f.name));
        for (v, to) in [(1e30, r.max.unwrap()), (-1e30, r.min.unwrap())] {
            let mut c = json!({"op":"animal"});
            c[f.name] = json!(v);
            let c: Command = serde_json::from_value(c).unwrap();
            let (_, notes) = animal_cmd::spec_of(&c).unwrap().validated().unwrap();
            assert!(notes.len() == 1 && notes[0].ends_with(&format!("used {}", to as f32)), "{}: {notes:?}", f.name);
        }
    }
}
