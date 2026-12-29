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
        (json!({"op":"animal","species":"dragon"}), "species", "cat"),
        (json!({"op":"animal","species":"horse"}), "species", "fox"),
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
    let walk = |file: &[&str]| s.creature_report("bo", file).unwrap()["walk_clip"].clone();
    assert_eq!(walk(&["bo"]), "walk");
    assert_eq!(walk(&["rex", "bo"]), "walk.1");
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

fn ok(s: &mut Session, c: Value) -> Value {
    let r = run(s, c.clone());
    assert_eq!(r["ok"], true, "{c}: {r}");
    r["result"].clone()
}

/// Where the corners of every triangle are at some moments of the walk, in
/// the exported file of `object`, read back and skinned.
fn walked(s: &mut Session, object: &str, clip: &str) -> Vec<Vec<crate::math::Point3>> {
    let r = ok(s, json!({"op":"export_glb","objects":[object],"include_hidden":true}));
    let mut t = Session::new();
    ok(&mut t, json!({"op":"import_gltf","data":r["glb_base64"],"name":"it"}));
    let mut out: Vec<Vec<crate::math::Point3>> = Vec::new();
    for time in [0.0, 0.11, 0.26, 0.4, 0.63] {
        ok(&mut t, json!({"op":"sample_action","action":clip,"time":time}));
        let m = t.display_mesh("it").unwrap();
        let p = m.positions();
        out.push(m.to_triangles().iter().flatten().map(|&v| p[v as usize]).collect());
    }
    // It does walk.
    assert!(gap(&out[0], &out[2]) > 0.01);
    out
}

/// The largest distance between points of the same number.
fn gap(a: &[crate::math::Point3], b: &[crate::math::Point3]) -> f32 {
    assert_eq!(a.len(), b.len());
    let d = a.iter().zip(b).map(|(a, b)| crate::math::length(crate::math::sub(*a, *b)));
    d.fold(0.0, f32::max)
}

/// The skinned file of `now` is that of `was`, moved by `a`, all the time.
fn walks_moved(now: &[Vec<crate::math::Point3>], was: &[Vec<crate::math::Point3>], a: &crate::scene_graph::Affine, what: &str) {
    for (k, (n, w)) in now.iter().zip(was).enumerate() {
        let w: Vec<_> = w.iter().map(|&p| a.point(p)).collect();
        let g = gap(n, &w);
        assert!(g < 2e-4, "{what}, moment {k}: {g}");
    }
}

/// However an animal is moved as a whole, its files show the same walk in
/// the new place, near and far, and its size and speed are the new ones.
#[test]
fn a_moved_animal_walks_in_its_new_place() {
    use crate::scene_graph::Affine;
    let mut s = Session::new();
    ok(&mut s, json!({"op":"animal","name":"rex"}));
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"floor","size":[20,1,20],"center":[0,-4,0]}));
    let was = ["rex", "rex_far"].map(|o| walked(&mut s, o, "walk"));
    let facts = |s: &Session| {
        let c = s.object("rex").unwrap().creature.clone().unwrap();
        (c.height_m, c.walk_speed_mps.unwrap())
    };
    let (height, speed) = facts(&s);
    let turned = |t: [f64; 3], deg: [f32; 3], k: f64| super::scene_cmd::trs_affine(t, deg, [k; 3]);
    let named = |r: &Value| r["changed_objects"].as_array().unwrap().contains(&json!("rex_far"));
    // (commands, the move; none: a plain move, read off the mesh)
    let cases = [
        (
            vec![json!({"op":"transform","object":"rex","target":"object","translate":[2,0.5,-1],"rotate_deg":[0,120,0],"scale":1.5,"pivot":"origin"})],
            Some(turned([2.0, 0.5, -1.0], [0.0, 120.0, 0.0], 1.5)),
        ),
        // Without a target, as nothing is selected.
        (vec![json!({"op":"transform","object":"rex","translate":[2,0,0]})], Some(turned([2.0, 0.0, 0.0], [0.0; 3], 1.0))),
        (
            vec![json!({"op":"set_transform","object":"rex","translate":[-1,0,2],"rotate_deg":[10,40,0],"scale":0.5})],
            Some(turned([-1.0, 0.0, 2.0], [10.0, 40.0, 0.0], 0.5)),
        ),
        (
            vec![
                json!({"op":"add_empty","name":"cart"}),
                json!({"op":"parent","objects":"rex","to":"cart"}),
                json!({"op":"set_transform","object":"cart","translate":[0,1,3],"rotate_deg":[0,-90,0]}),
            ],
            Some(turned([0.0, 1.0, 3.0], [0.0, -90.0, 0.0], 1.0)),
        ),
        (vec![json!({"op":"place","object":"rex","on":"floor","at":[3,2]})], None),
        (vec![json!({"op":"align","object":"rex","to":"floor","axis":"x","mode":"min","target_mode":"max"})], None),
        (vec![json!({"op":"snap_to_surface","object":"rex","target":"floor"})], None),
    ];
    for (commands, a) in cases {
        let what = commands[0]["op"].as_str().unwrap().to_string();
        let at = |s: &Session| s.object("rex").unwrap().mesh.positions()[0].map(f64::from);
        let from = at(&s);
        let n = commands.len();
        let mut last = Value::Null;
        for c in commands {
            last = ok(&mut s, c);
        }
        assert!(named(&last), "{what}: {last}");
        assert!(last["warnings"].to_string().contains("'rex_rig' moved with 'rex'"), "{what}: {last}");
        let to = at(&s);
        let a = a.unwrap_or_else(|| Affine::translation(std::array::from_fn(|k| to[k] - from[k])));
        assert!(gap(&[a.point([0.0; 3])], &[[0.0; 3]]) > 1.0, "{what} moved nothing");
        for (o, was) in ["rex", "rex_far"].iter().zip(&was) {
            walks_moved(&walked(&mut s, o, "walk"), was, &a, &format!("{what} {o}"));
        }
        let k = libm::cbrt(a.det()) as f32;
        let (h, v) = facts(&s);
        assert!((h - height * k).abs() < 1e-5 && (v - speed * k).abs() < 1e-5, "{what}: {h} {v}");
        // Undone, all of it is back.
        ok(&mut s, json!({"op":"undo","steps":n}));
        assert_eq!(facts(&s), (height, speed));
        walks_moved(&walked(&mut s, "rex", "walk"), &was[0], &Affine::IDENTITY, "undo");
    }
}

/// What a skeleton cannot follow is refused, and nothing has moved then.
#[test]
fn an_animal_is_not_stretched_mirrored_or_torn() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"animal","name":"rex"}));
    ok(&mut s, json!({"op":"duplicate","object":"rex_far","name":"collar"}));
    let state = |s: &Session| (s.objects().to_vec(), s.skeletons.clone());
    let before = state(&s);
    for (c, says) in [
        (json!({"op":"transform","object":"rex","target":"object","scale":[1,2,1]}), "leg_length"),
        (json!({"op":"transform","object":"rex","target":"object","scale":[-1,1,1]}), "leg_length"),
        (json!({"op":"set_transform","object":"rex","scale":[1,2,1]}), "leg_length"),
        // Something else on its skeleton stays behind.
        (json!({"op":"transform","object":"rex","target":"object","translate":[1,0,0]}), "collar"),
    ] {
        let r = run(&mut s, c.clone());
        assert_eq!(r["ok"], false, "{c}: {r}");
        assert!(r["error"].to_string().contains(says), "{c}: {r}");
        let now = state(&s);
        assert!(now.1 == before.1, "{c}");
        assert!(now.0.iter().zip(&before.0).all(|(a, b)| a.mesh == b.mesh && a.node == b.node), "{c}");
    }
    // Moving nothing, or one corner, is no reason to say anything; moving
    // every corner is.
    let w = ok(&mut s, json!({"op":"transform","object":"rex","target":"object","translate":[0,0,0]}));
    assert!(!w["warnings"].to_string().contains("rex_rig"), "{w}");
    let w = ok(&mut s, json!({"op":"transform","object":"rex","vertices":[0],"translate":[0,0.001,0]}));
    assert!(!w["warnings"].to_string().contains("is an animal"), "{w}");
    let every: Vec<u32> = (0..s.object("rex").unwrap().mesh.num_vertices() as u32).collect();
    let r = run(&mut s, json!({"op":"transform","object":"rex","vertices":every,"translate":[0,0.001,0]}));
    assert!(r["result"]["warnings"].to_string().contains("is an animal"), "{r}");
}

/// What is not an animal is moved without a word about animals or
/// skeletons, in every way the warnings above can come up.
#[test]
fn a_plain_cube_gets_no_animal_warning() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"animal","name":"rex"}));
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"box"}));
    for c in [
        json!({"op":"transform","object":"box","target":"object","scale":2}),
        json!({"op":"transform","object":"box","target":"object","scale":[1,2,1]}),
        json!({"op":"transform","object":"box","translate":[1,0,0]}),
        json!({"op":"transform","object":"box","vertices":[0,1,2,3,4,5,6,7],"translate":[0,1,0]}),
        json!({"op":"set_transform","object":"box","translate":[3,0,0]}),
        json!({"op":"duplicate","object":"box","translate":[0,0,2]}),
    ] {
        let r = ok(&mut s, c.clone());
        let w = r["warnings"].to_string();
        assert!(!w.contains("animal") && !w.contains("skeleton"), "{c}: {w}");
        assert!(r["creature"].is_null(), "{c}: {r}");
    }
}

/// A duplicate is a second animal: its own skeleton, far version and clips,
/// which move without the first.
#[test]
fn a_duplicated_animal_is_a_second_one() {
    use crate::scene_graph::Affine;
    let mut s = Session::new();
    ok(&mut s, json!({"op":"animal","name":"rex"}));
    let was = ["rex", "rex_far"].map(|o| walked(&mut s, o, "walk"));
    let r = ok(&mut s, json!({"op":"duplicate","object":"rex","name":"bo","translate":[2,0,0],"scale":2,"pivot":"origin"}));
    assert_eq!(r["created_objects"], json!(["bo", "bo_far"]), "{r}");
    assert_eq!(r["creature"]["skeleton"], "bo_rig", "{r}");
    assert_eq!(r["creature"]["far_object"], "bo_far", "{r}");
    assert_eq!(r["creature"]["clips"], json!(["idle.1", "walk.1"]), "{r}");
    assert!(s.object("bo_far").unwrap().hidden);
    let (rex, bo) = (|s: &Session| s.object("rex").unwrap().creature.clone().unwrap(), |s: &Session| s.object("bo").unwrap().creature.clone().unwrap());
    assert!((bo(&s).height_m - 2.0 * rex(&s).height_m).abs() < 1e-5);
    let a = Affine { m: [[2.0, 0.0, 0.0], [0.0, 2.0, 0.0], [0.0, 0.0, 2.0]], t: [2.0, 0.0, 0.0] };
    for (k, o) in ["rex", "rex_far"].iter().enumerate() {
        walks_moved(&walked(&mut s, o, "walk"), &was[k], &Affine::IDENTITY, o);
    }
    // Alone in a file its clips have the plain names.
    for (k, o) in ["bo", "bo_far"].iter().enumerate() {
        walks_moved(&walked(&mut s, o, "walk"), &was[k], &a, o);
    }
    assert_eq!(clips_of(&mut s, json!(["rex", "bo"])), ["idle", "walk", "idle.1", "walk.1"]);
    let both = ["rex", "bo"];
    assert!(both.iter().all(|o| s.creature_report(o, &both).is_some()));
    // The first one's clips are its own.
    ok(&mut s, json!({"op":"delete_action","action":"walk"}));
    assert_eq!(clips_of(&mut s, json!(["bo"])), ["idle", "walk"]);
    // A third, of an animal that lost its walk, does not claim another's.
    let r = ok(&mut s, json!({"op":"duplicate","object":"rex","name":"cy"}));
    assert_eq!(clips_of(&mut s, json!(["cy"])), ["idle"], "{r}");
    ok(&mut s, json!({"op":"undo","steps":3}));
    assert_eq!((s.objects().len(), s.skeletons.len(), s.actions.len()), (2, 1, 2));
}

/// Transform keys of a placed animal act about its own origin, and a
/// duplicate's about the duplicate's, also when it is moved again.
#[test]
fn a_placed_animals_keys_go_with_each_copy() {
    use crate::scene_graph::Affine;
    let mut s = Session::new();
    ok(&mut s, json!({"op":"animal","name":"rex"}));
    let place = super::scene_cmd::trs_affine([1.0, 0.0, 2.0], [0.0, 30.0, 0.0], [2.0; 3]);
    ok(&mut s, json!({"op":"set_transform","object":"rex","translate":[1,0,2],"rotate_deg":[0,30,0],"scale":2}));
    for (t, a) in [(0, 0), (1, 90)] {
        let r = ok(&mut s, json!({"op":"keyframe","action":"spin","object":"rex","time":t,"transform":{"euler":[0,a,0]}}));
        assert!(!r["warnings"].to_string().contains("act about"), "{r}");
    }
    let shown = |s: &mut Session, o: &str, clip: &str| {
        ok(s, json!({"op":"sample_action","action":clip,"time":1}));
        let p = s.display_mesh(o).unwrap().positions().to_vec();
        ok(s, json!({"op":"undo"}));
        p
    };
    let to = |p: &[crate::math::Point3], a: &Affine| p.iter().map(|&p| a.point(p)).collect::<Vec<_>>();
    let rest = s.object("rex").unwrap().mesh.positions().to_vec();
    let turn = super::scene_cmd::trs_affine([0.0; 3], [0.0, 90.0, 0.0], [1.0; 3]);
    let about = place.mul(&turn).mul(&place.inverse().unwrap());
    let rex = shown(&mut s, "rex", "spin");
    assert!(gap(&rex, &to(&rest, &about)) < 2e-4);

    ok(&mut s, json!({"op":"duplicate","object":"rex","name":"bo","translate":[5,0,0]}));
    let by = Affine::translation([5.0, 0.0, 0.0]);
    assert!(gap(&shown(&mut s, "bo", "spin.1"), &to(&rex, &by)) < 2e-4);
    ok(&mut s, json!({"op":"set_transform","object":"bo","translate":[6,1,-3]}));
    let by = Affine::translation([5.0, 1.0, -5.0]);
    assert!(gap(&shown(&mut s, "bo", "spin.1"), &to(&rex, &by)) < 2e-4);
    assert!(gap(&shown(&mut s, "rex", "spin"), &rex) < 1e-6);
}

/// The faces of a copy count per object, and all of them for the session.
#[test]
fn a_duplicate_counts_its_far_version_apart() {
    let mut s = Session::new();
    let c = ok(&mut s, json!({"op":"animal","name":"rex"}))["creature"].clone();
    let (near, far) = (c["triangles"].as_u64().unwrap(), c["far_triangles"].as_u64().unwrap());
    let copy = json!({"op":"duplicate","object":"rex","name":"bo"});
    for (limits, fits) in [
        (json!({"op":"set_limits","max_faces":near - 1}), false),
        (json!({"op":"set_limits","max_faces":near}), true),
        (json!({"op":"set_limits","max_total_faces":2 * (near + far) - 1}), false),
        (json!({"op":"set_limits","max_total_faces":2 * (near + far)}), true),
    ] {
        ok(&mut s, limits.clone());
        let r = run(&mut s, copy.clone());
        assert_eq!(r["ok"], fits, "{limits}: {r}");
        if fits {
            ok(&mut s, json!({"op":"undo"}));
        } else {
            assert_eq!(r["error"]["code"], "budget_exceeded", "{r}");
        }
    }
}

/// A collar joined to the animal is part of the animal.
#[test]
fn a_join_with_one_animal_is_that_animal() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"animal","name":"rex"}));
    let was = walked(&mut s, "rex_far", "walk");
    let faces = s.object("rex").unwrap().mesh.num_faces();
    let speed = s.creature_report("rex", &["rex"]).unwrap()["walk_speed_mps"].clone();
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"collar","size":0.1,"center":[0,0.5,0.2]}));
    ok(&mut s, json!({"op":"transfer_weights","from":"rex","object":"collar"}));
    for (order, name) in [(["rex", "collar"], "rex"), (["collar", "rex"], "bo")] {
        let r = ok(&mut s, json!({"op":"join","objects":order,"name":name}));
        let w = r["warnings"].to_string();
        assert!(w.contains("still an animal") && w.contains("'rex_far' does not have"), "{r}");
        assert_eq!(r["creature"]["species"], "dog", "{r}");
        assert!(s.object(name).unwrap().mesh.num_faces() > faces);
        let c = s.creature_report(name, &[name]).unwrap();
        assert_eq!((&c["walk_speed_mps"], &c["far_object"]), (&speed, &json!("rex_far")));
        // It still moves as one, and the file has its clips.
        ok(&mut s, json!({"op":"transform","object":name,"target":"object","translate":[1,0,0]}));
        walks_moved(&walked(&mut s, "rex_far", "walk"), &was, &crate::scene_graph::Affine::translation([1.0, 0.0, 0.0]), name);
        assert_eq!(clips_of(&mut s, json!([name])), ["idle", "walk"]);
        ok(&mut s, json!({"op":"undo","steps":2}));
    }
    // The parts stay: so does the animal.
    let r = ok(&mut s, json!({"op":"join","objects":["rex","collar"],"name":"both","keep_sources":true}));
    assert!(r["warnings"].to_string().contains("the animal is still 'rex'") && r["creature"].is_null(), "{r}");
    assert!(s.creature_report("both", &["both"]).is_none() && s.creature_report("rex", &["rex"]).is_some());
    ok(&mut s, json!({"op":"undo"}));
    // Two animals (on one skeleton, or they cannot be joined at all).
    ok(&mut s, json!({"op":"duplicate","object":"rex","name":"bo"}));
    ok(&mut s, json!({"op":"transfer_weights","from":"rex","object":"bo"}));
    let r = ok(&mut s, json!({"op":"join","objects":["rex","bo"],"name":"pack"}));
    let w = r["warnings"].to_string();
    assert!(w.contains("'rex', 'bo' were animals") && w.contains("ordinary object"), "{r}");
    assert!(s.creature_report("pack", &["pack"]).is_none());
    // Without an animal, nothing is said.
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"a"}));
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"b"}));
    let r = ok(&mut s, json!({"op":"join","objects":["a","b"]}));
    assert!(!r["warnings"].to_string().contains("animal"), "{r}");
}

/// Everything an animal brought goes with it, and comes back with it; the
/// next one of that name is the same as the first.
#[test]
fn a_deleted_animal_leaves_nothing_behind() {
    let mut s = Session::new();
    let make = json!({"op":"animal","name":"rex"});
    ok(&mut s, make.clone());
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"box"}));
    ok(&mut s, json!({"op":"set_material","object":"box","name":"red","color":[1,0,0,1]}));
    let file = |s: &mut Session| ok(s, json!({"op":"export_glb","objects":["rex","rex_far"],"include_hidden":true}))["glb_base64"].clone();
    let was = file(&mut s);
    let r = ok(&mut s, json!({"op":"delete_object","object":"rex"}));
    assert_eq!(r["deleted_objects"], json!(["rex", "rex_far"]), "{r}");
    let w = r["warnings"].to_string();
    assert!(w.contains("rex_rig") && w.contains("'idle', 'walk'"), "{r}");
    let count = |s: &Session| (s.objects().len(), s.skeletons.len(), s.actions.len());
    assert_eq!(count(&s), (1, 0, 0));
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(count(&s), (3, 1, 2));
    assert!(file(&mut s) == was, "undo brings all of it back");
    ok(&mut s, json!({"op":"redo"}));
    assert_eq!(count(&s), (1, 0, 0));
    let r = ok(&mut s, make);
    assert_eq!(r["created_objects"], json!(["rex", "rex_far"]), "{r}");
    assert_eq!((&r["creature"]["skeleton"], &r["creature"]["clips"]), (&json!("rex_rig"), &json!(["idle", "walk"])), "{r}");
    let names: Vec<&str> = s.materials.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["rex_coat", "red"]);
    assert!(file(&mut s) == was, "the same animal again");

    // What something else uses stays: the skeleton of a collar, and a clip
    // that moves the box too.
    ok(&mut s, json!({"op":"duplicate","object":"rex_far","name":"collar"}));
    let r = ok(&mut s, json!({"op":"delete_object","object":"rex"}));
    assert_eq!(r["deleted_objects"], json!(["rex", "rex_far"]), "{r}");
    assert_eq!(count(&s), (2, 1, 2));
    assert!(!r["warnings"].to_string().contains("rex_rig"), "{r}");
    ok(&mut s, json!({"op":"undo","steps":2}));
    ok(&mut s, json!({"op":"keyframe","action":"walk","object":"box","time":0,"transform":{"translation":[0,1,0]}}));
    let r = ok(&mut s, json!({"op":"delete_object","object":"rex"}));
    let w = r["warnings"].to_string();
    assert!(w.contains("clips 'idle' and its joint keys in 'walk';"), "{r}");
    assert_eq!(count(&s), (1, 0, 1));
}

/// The names of the skeletons and of the actions in the session.
fn rigs_and_clips(s: &Session) -> (Vec<&str>, Vec<&str>) {
    (
        s.skeletons.iter().map(|k| k.name.as_str()).collect(),
        s.actions.iter().map(|a| a.name.as_str()).collect(),
    )
}

fn turn_head(action: &str, rig: &str, joint: &str) -> Value {
    json!({"op":"keyframe","action":action,"skeleton":rig,"time":0,"joints":{joint:{"euler":[20,0,0]}}})
}

/// A skeleton the user made and bound the animal to is not the animal's.
#[test]
fn a_deleted_animal_leaves_the_users_skeleton() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"animal","name":"rex"}));
    ok(&mut s, json!({"op":"create_skeleton","name":"my_rig","joints":[{"name":"low","head":[0,0,0]},{"name":"high","parent":"low","head":[0,0.3,0],"tail":[0,0.6,0]}]}));
    ok(&mut s, turn_head("dance", "my_rig", "high"));
    ok(&mut s, json!({"op":"auto_weights","objects":["rex"],"skeleton":"my_rig"}));
    assert_eq!(s.object("rex").unwrap().skeleton.as_deref(), Some("my_rig"));
    let dance = s.actions.iter().find(|a| a.name == "dance").unwrap().clone();
    let r = ok(&mut s, json!({"op":"delete_object","object":"rex"}));
    // What the animal brought is used by nothing any more, and goes.
    assert_eq!(rigs_and_clips(&s), (vec!["my_rig"], vec!["dance"]), "{r}");
    assert_eq!(s.actions[0], dance);
    assert_eq!(r["deleted_objects"], json!(["rex", "rex_far"]), "{r}");
    let w = r["warnings"].to_string();
    assert!(w.contains("'rex_rig'") && !w.contains("my_rig") && !w.contains("dance"), "{r}");
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(rigs_and_clips(&s), (vec!["rex_rig", "my_rig"], vec!["idle", "walk", "dance"]));
}

/// A clip the user made or changed stays, with the skeleton it moves.
#[test]
fn a_deleted_animal_leaves_the_users_clips() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"animal","name":"rex"}));
    let hop = json!({"op":"keyframe","action":"walk","object":"rex","time":0,"transform":{"translation":[0,0.1,0]}});
    // (what the user does, the clips that stay)
    for (does, stay) in [
        (vec![turn_head("wag", "rex_rig", "tail.1")], vec!["wag"]),
        (vec![turn_head("walk", "rex_rig", "head")], vec!["walk"]),
        (vec![turn_head("idle", "rex_rig", "head"), turn_head("wag", "rex_rig", "tail.1")], vec!["idle", "wag"]),
        (vec![hop], vec!["walk"]),
        // A clip of the same name, made anew.
        (vec![json!({"op":"delete_action","action":"walk"}), turn_head("walk", "rex_rig", "head")], vec!["walk"]),
        // A size and a place of its own do not change its clips.
        (vec![json!({"op":"set_transform","object":"rex","translate":[1,0,0],"scale":2})], vec![]),
    ] {
        for c in &does {
            ok(&mut s, c.clone());
        }
        let r = ok(&mut s, json!({"op":"delete_object","object":"rex"}));
        let rigs = if stay.is_empty() { vec![] } else { vec!["rex_rig"] };
        assert_eq!(rigs_and_clips(&s), (rigs, stay.clone()), "{does:?}: {r}");
        assert!(s.objects().is_empty(), "{r}");
        let why = r["warnings"].as_array().unwrap().iter().map(|w| w.as_str().unwrap()).find(|w| w.contains("stays, with"));
        assert_eq!(why.is_some(), !stay.is_empty(), "{r}");
        for c in &stay {
            assert!(why.unwrap().contains(&format!("'{c}'")) && why.unwrap().contains("'rex_rig'"), "{r}");
            let a = s.actions.iter().find(|a| a.name == *c).unwrap();
            assert!(a.channels.iter().any(|c| matches!(c.target, anim_cmd::NamedTarget::Joint { .. })), "{c} keeps its joint keys");
        }
        ok(&mut s, json!({"op":"undo","steps":does.len() + 1}));
        assert_eq!(rigs_and_clips(&s), (vec!["rex_rig"], vec!["idle", "walk"]));
    }
    // The same for a copy, whose clips have other names.
    ok(&mut s, json!({"op":"duplicate","object":"rex","name":"bo"}));
    ok(&mut s, turn_head("walk.1", "bo_rig", "head"));
    ok(&mut s, json!({"op":"delete_object","object":"bo"}));
    assert_eq!(rigs_and_clips(&s), (vec!["rex_rig", "bo_rig"], vec!["idle", "walk", "walk.1"]));
}

/// Two animals on one skeleton: it stays until the last one goes.
#[test]
fn a_deleted_animal_leaves_a_skeleton_another_one_uses() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"animal","name":"rex"}));
    ok(&mut s, json!({"op":"duplicate","object":"rex","name":"bo"}));
    ok(&mut s, json!({"op":"transfer_weights","from":"rex","object":"bo"}));
    let all = (vec!["rex_rig", "bo_rig"], vec!["idle", "walk", "idle.1", "walk.1"]);
    assert_eq!(rigs_and_clips(&s), all);
    // The one that walks on the other's skeleton: only its own things go.
    let r = ok(&mut s, json!({"op":"delete_object","object":"bo"}));
    assert_eq!(r["deleted_objects"], json!(["bo", "bo_far"]), "{r}");
    assert_eq!(rigs_and_clips(&s), (vec!["rex_rig"], vec!["idle", "walk"]), "{r}");
    ok(&mut s, json!({"op":"undo"}));
    // The one whose skeleton both use.
    let was = walked(&mut s, "bo", "walk");
    let r = ok(&mut s, json!({"op":"delete_object","object":"rex"}));
    assert_eq!(r["deleted_objects"], json!(["rex", "rex_far"]), "{r}");
    assert_eq!(rigs_and_clips(&s), all, "{r}");
    assert!(walked(&mut s, "bo", "walk") == was, "bo walks as before");
}

/// Checkpoints and redo hold everything a delete or a join of an animal
/// changes.
#[test]
fn a_deleted_or_joined_animal_restores_and_redoes() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"animal","name":"rex"}));
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"collar","size":0.1,"center":[0,0.5,0.2]}));
    ok(&mut s, json!({"op":"transfer_weights","from":"rex","object":"collar"}));
    ok(&mut s, json!({"op":"checkpoint","name":"cp"}));
    // All of it: objects and what they are, skeletons, clips.
    let state = |s: &Session| {
        let objects: Vec<_> = s.objects().iter().map(|o| (o.name.clone(), o.mesh.positions().to_vec(), o.skeleton.clone(), o.hidden, o.creature.clone())).collect();
        let rigs: Vec<_> = s.skeletons.iter().map(|k| (k.name.clone(), k.skeleton.clone())).collect();
        (objects, rigs, s.actions.clone())
    };
    let was = state(&s);
    for (does, animal) in [
        (vec![json!({"op":"delete_object","object":"collar"}), json!({"op":"delete_object","object":"rex"})], None),
        (vec![json!({"op":"join","objects":["rex","collar"]})], Some("rex")),
        (vec![json!({"op":"join","objects":["rex","collar"],"name":"both"})], Some("both")),
    ] {
        for c in &does {
            ok(&mut s, c.clone());
        }
        let done = state(&s);
        assert!(done != was, "{does:?}");
        let is_animal = |s: &Session| {
            for o in ["rex", "both"] {
                assert_eq!(s.creature_report(o, &[o]).is_some(), animal == Some(o), "{o} after {does:?}");
            }
        };
        is_animal(&s);
        ok(&mut s, json!({"op":"undo","steps":does.len()}));
        assert!(state(&s) == was, "undo of {does:?}");
        ok(&mut s, json!({"op":"redo","steps":does.len()}));
        assert!(state(&s) == done, "redo of {does:?}");
        is_animal(&s);
        ok(&mut s, json!({"op":"restore","name":"cp"}));
        assert!(state(&s) == was, "restore after {does:?}");
        assert!(s.creature_report("rex", &["rex"]).unwrap()["walk_speed_mps"].as_f64().unwrap() > 0.0);
        // The restore is one step of its own.
        ok(&mut s, json!({"op":"undo"}));
        assert!(state(&s) == done, "undo of the restore after {does:?}");
        ok(&mut s, json!({"op":"undo","steps":does.len()}));
        assert!(state(&s) == was);
    }
}

/// The walking speed is that of the walk the animal was made with.
#[test]
fn a_changed_walk_has_no_known_speed() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"animal","name":"rex"}));
    let speed = |s: &Session, o: &str| s.creature_report(o, &[o]).unwrap()["walk_speed_mps"].clone();
    let was = speed(&s, "rex");
    assert!(was.as_f64().unwrap() > 0.0);
    let nod = json!({"op":"keyframe","action":"walk","skeleton":"rex_rig","time":0,"joints":{"head":{"euler":[20,0,0]}}});
    let wag = json!({"op":"keyframe","action":"wag","skeleton":"rex_rig","time":0,"joints":{"head":{"euler":[20,0,0]}}});
    let gone = json!({"op":"delete_action","action":"walk"});
    // (what is done, whether it is still that walk)
    for (commands, same) in [
        (vec![wag], true),
        (vec![json!({"op":"set_transform","object":"rex","translate":[1,0,0]})], true),
        (vec![nod.clone()], false),
        (vec![gone.clone()], false),
        (vec![gone, nod], false),
    ] {
        for c in &commands {
            ok(&mut s, c.clone());
        }
        assert_eq!(speed(&s, "rex"), if same { was.clone() } else { Value::Null }, "{commands:?}");
        // A copy has the same walk, and says the same.
        let r = ok(&mut s, json!({"op":"duplicate","object":"rex","name":"bo"}));
        assert_eq!(r["creature"]["walk_speed_mps"].is_null(), !same, "{commands:?}: {r}");
        assert_eq!(speed(&s, "bo").is_null(), !same, "{commands:?}");
        ok(&mut s, json!({"op":"undo","steps":commands.len() + 1}));
        assert_eq!(speed(&s, "rex"), was);
    }
}

/// The far version has its animal's place in the scene and follows a new
/// name of either.
#[test]
fn a_far_version_keeps_to_its_animal() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"animal","name":"rex"}));
    ok(&mut s, json!({"op":"add_empty","name":"cart","translate":[1,0,0]}));
    let same = |s: &Session, far: &str| {
        let place = |o: &str| s.object(o).unwrap().node().map(|n| (n.parent.clone(), n.frame, n.collections.clone()));
        assert_eq!(place("rex"), place(far));
    };
    for c in [
        json!({"op":"parent","objects":"rex","to":"cart"}),
        json!({"op":"collection","name":"pets","objects":"rex"}),
        json!({"op":"rename_object","object":"rex_far","name":"lod"}),
        json!({"op":"set_transform","object":"rex","translate":[0,0,3]}),
        json!({"op":"unparent","objects":"rex"}),
    ] {
        ok(&mut s, c.clone());
        let far = if s.object("lod").is_some() { "lod" } else { "rex_far" };
        assert!(s.object("rex").unwrap().node().is_some(), "{c}");
        same(&s, far);
    }
    ok(&mut s, json!({"op":"undo","steps":3}));
    same(&s, "rex_far");
    assert_eq!(s.object("rex").unwrap().creature.as_ref().unwrap().far_object, "rex_far");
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
            let (_, notes) = animal_cmd::spec_of(&c, false).unwrap().validated().unwrap();
            assert!(notes.len() == 1 && notes[0].ends_with(&format!("used {}", to as f32)), "{}: {notes:?}", f.name);
        }
    }
}

/// `query` says which version an animal is, also of a copy; its far version
/// and other objects have none.
#[test]
fn query_says_an_animals_version() {
    let mut s = Session::new();
    ok(&mut s, json!([{"op":"animal","name":"rex"},{"op":"animal","name":"old","species":"cat","version":1},
        {"op":"duplicate","object":"old","name":"copy"},{"op":"create_primitive","kind":"cube","name":"box"}]));
    let mut made = |n: &str| ok(&mut s, json!({"op":"query","object":n}))["query"]["animal"].clone();
    assert_eq!(made("rex"), json!({"species":"dog","spec_version":2}));
    assert_eq!(made("old"), json!({"species":"cat","spec_version":1}));
    assert_eq!(made("copy"), made("old"));
    assert!(made("rex_far").is_null() && made("box").is_null());
}

/// Replaying a log of 0.7.0, an `animal` without a `version` (or with null)
/// is version 1; one that names its version always gets that.
#[cfg(feature = "replay-060")]
#[test]
fn logs_of_070_get_its_animals() {
    let mut s = Session::new();
    let made = |s: &mut Session, version: Option<Value>| {
        let mut c = json!({"op":"animal","name":"rex"});
        if let Some(v) = version {
            c["version"] = v;
        }
        let v = ok(s, c)["creature"]["spec_version"].clone();
        let p = s.object("rex").unwrap().mesh.positions().to_vec();
        ok(s, json!({"op":"undo"}));
        (v, p)
    };
    let new = made(&mut s, None);
    let old = made(&mut s, Some(json!(1)));
    assert_eq!((&new.0, &old.0), (&json!(2), &json!(1)));
    assert!(new.1 != old.1);
    s.set_replay_070(true);
    assert!(made(&mut s, None) == old);
    assert!(made(&mut s, Some(Value::Null)) == old);
    assert!(made(&mut s, Some(json!(1))) == old);
    assert!(made(&mut s, Some(json!(2))) == new);
    s.set_replay_070(false);
    assert!(made(&mut s, None) == new);
    assert!(made(&mut s, Some(Value::Null)) == new);
}
