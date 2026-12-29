//! Scene graph cases found in review: links kept by edits of a copy,
//! instance budgets, transforms scaled to nothing, skeletons that move with
//! a parent, and fields that name objects.

use super::*;
use crate::io::base64;
use serde_json::Value;

fn run(s: &mut Session, cmd: Value) -> Value {
    serde_json::from_str(&s.apply_json(&cmd.to_string())).unwrap()
}

fn ok(s: &mut Session, cmd: Value) -> Value {
    let out = run(s, cmd.clone());
    assert_eq!(out["ok"], true, "command {cmd} failed: {out}");
    out["result"].clone()
}

/// A failed command changes nothing.
fn err(s: &mut Session, cmd: Value) -> Value {
    let before = (s.objects().to_vec(), s.skeletons.clone());
    let out = run(s, cmd.clone());
    assert_eq!(out["ok"], false, "command {cmd} should fail: {out}");
    assert_eq!(before.0.len(), s.objects().len());
    for (a, b) in before.0.iter().zip(s.objects()) {
        assert!(a.name == b.name && a.mesh == b.mesh && a.node == b.node, "{cmd} changed {}", a.name);
    }
    assert_eq!(before.1, s.skeletons, "{cmd} changed a skeleton");
    out["error"].clone()
}

fn bx(s: &mut Session, name: &str, size: [f32; 3], center: [f32; 3]) {
    ok(s, json!({"op":"create_primitive","kind":"cube","name":name,"size":size,"center":center}));
}

fn node(s: &mut Session, name: &str) -> Value {
    ok(s, json!({"op":"query","object":name,"include":["transform"]}))["query"]["node"].clone()
}

fn shared_ptr(s: &Session, name: &str) -> *const super::scene_cmd::SharedMesh {
    Arc::as_ptr(s.object(name).unwrap().shared().expect(name).0)
}

/// `n` cubes of a `rocks` set over a 10 x 10 ground.
fn rocks(n: usize) -> Session {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"grid","name":"ground","nx":1,"ny":1,"size_x":10,"size_y":10}));
    ok(&mut s, json!({"op":"transform","object":"ground","target":"object","rotate_deg":[-90,0,0]}));
    bx(&mut s, "rock", [0.2; 3], [0.0, 0.1, 0.0]);
    ok(&mut s, json!({"op":"scatter","objects":"rock","on":"ground","name":"rocks","count":n,"seed":1}));
    s
}

// ----- 1: an edit of one copy with another copy as operand ---------------

#[cfg(feature = "boolean")]
#[test]
fn boolean_with_its_own_copy_keeps_the_link() {
    let mut s = Session::new();
    bx(&mut s, "a", [1.0; 3], [0.0; 3]);
    ok(&mut s, json!({"op":"duplicate","object":"a","name":"b","linked":true,"translate":[0.5,0,0]}));
    let was = shared_ptr(&s, "b");
    ok(&mut s, json!({"op":"boolean","object":"a","with":"b","mode":"difference"}));
    assert_eq!(shared_ptr(&s, "a"), shared_ptr(&s, "b"), "still one mesh");
    assert_ne!(shared_ptr(&s, "a"), was);
    assert_eq!(node(&mut s, "b")["users"], 2);
    let (a, b) = (s.object("a").unwrap(), s.object("b").unwrap());
    let (ba, bb) = (
        object_bboxes(a).0.unwrap(),
        object_bboxes(b).0.unwrap(),
    );
    assert!((ba.size[0] - 0.5).abs() < 1e-5 && (bb.size[0] - 0.5).abs() < 1e-5, "{ba:?} {bb:?}");
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(shared_ptr(&s, "a"), was);
    assert_eq!(shared_ptr(&s, "b"), was);
    ok(&mut s, json!({"op":"redo"}));
    assert_eq!(shared_ptr(&s, "a"), shared_ptr(&s, "b"));
}

#[test]
fn shrinkwrap_between_copies_keeps_the_link() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"ico_sphere","name":"a","subdivisions":2}));
    ok(&mut s, json!({"op":"duplicate","object":"a","name":"b","linked":true,"scale":2}));
    ok(&mut s, json!({"op":"shrinkwrap","object":"a","target":"b"}));
    assert_eq!(shared_ptr(&s, "a"), shared_ptr(&s, "b"));
    assert_eq!(node(&mut s, "a")["users"], 2);
}

// ----- 2: instances in a file --------------------------------------------

/// `doc` with `bin` as a GLB, base64.
fn pack(doc: &Value, bin: &[u8]) -> String {
    let mut j = doc.to_string().into_bytes();
    while j.len() % 4 != 0 {
        j.push(b' ');
    }
    let mut o = b"glTF\x02\0\0\0".to_vec();
    o.extend(((28 + j.len() + bin.len()) as u32).to_le_bytes());
    o.extend((j.len() as u32).to_le_bytes());
    o.extend(b"JSON");
    o.extend(&j);
    o.extend((bin.len() as u32).to_le_bytes());
    o.extend(b"BIN\0");
    o.extend(bin);
    base64::encode(&o)
}

/// One triangle, and a TRANSLATION accessor of `count` instances that
/// `nodes` nodes use; `backed`: with data behind it.
fn instanced(count: usize, nodes: usize, backed: bool) -> String {
    let mut bin: Vec<u8> = [0f32, 0., 0., 1., 0., 0., 0., 1., 0.].iter().flat_map(|x| x.to_le_bytes()).collect();
    let mut acc = json!({"componentType":5126,"type":"VEC3","count":count});
    let mut views = vec![json!({"buffer":0,"byteLength":36})];
    if backed {
        acc["bufferView"] = json!(1);
        views.push(json!({"buffer":0,"byteOffset":36,"byteLength":count * 12}));
        bin.resize(36 + count * 12, 0);
    }
    let node = json!({"mesh":0,"extensions":{"EXT_mesh_gpu_instancing":{"attributes":{"TRANSLATION":1}}}});
    pack(
        &json!({
            "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":(0..nodes).collect::<Vec<_>>()}],
            "extensionsUsed":["EXT_mesh_gpu_instancing"],
            "nodes": vec![node; nodes],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
            "accessors":[{"componentType":5126,"type":"VEC3","count":3,"bufferView":0,"min":[0,0,0],"max":[1,1,0]}, acc],
            "bufferViews":views,"buffers":[{"byteLength":bin.len()}]
        }),
        &bin,
    )
}

#[test]
fn file_instances_need_data_and_share_one_limit() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"import_gltf","data":instanced(100, 2, true)}));
    // No bytes behind the copies.
    let e = err(&mut Session::new(), json!({"op":"import_gltf","data":instanced(1000, 1, false)}));
    assert_eq!(e["code"], "import", "{e}");
    // Each node is below the limit, the file is not.
    let e = err(&mut Session::new(), json!({"op":"import_gltf","data":instanced(600_000, 2, true)}));
    assert!(e["code"] == "import" || e["code"] == "budget_exceeded", "{e}");
}

#[test]
fn file_instances_count_in_the_budget() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"set_limits","max_total_faces":5000}));
    let e = err(&mut s, json!({"op":"import_gltf","data":instanced(10_000, 1, true)}));
    assert_eq!(e["code"], "budget_exceeded", "{e}");
}

#[test]
fn flattened_instances_are_reported() {
    let mut s = Session::new();
    let r = ok(&mut s, json!({"op":"import_gltf","data":instanced(100, 1, true),"keep_nodes":false}));
    assert!(r["warnings"].to_string().contains("instance"), "{r}");
}

#[test]
fn a_file_whose_nodes_are_all_flat_is_an_error() {
    let mut s = Session::new();
    bx(&mut s, "a", [1.0; 3], [0.0; 3]);
    let node = json!({"mesh":0,"scale":[0,0,0]});
    let bin: Vec<u8> = [0f32, 0., 0., 1., 0., 0., 0., 1., 0.].iter().flat_map(|x| x.to_le_bytes()).collect();
    let doc = |nodes: Value, roots: Value| {
        pack(
            &json!({
                "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":roots}],"nodes":nodes,
                "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
                "accessors":[{"componentType":5126,"type":"VEC3","count":3,"bufferView":0,"min":[0,0,0],"max":[1,1,0]}],
                "bufferViews":[{"buffer":0,"byteLength":36}],"buffers":[{"byteLength":36}]
            }),
            &bin,
        )
    };
    let flat = doc(json!([{"name":"r","children":[1,2]}, node, node]), json!([0]));
    // The parent alone is left: an empty, and no mesh.
    let r = run(&mut s, json!({"op":"import_gltf","data":flat}));
    assert_eq!(r["ok"], true, "{r}");
    assert!(r["result"]["object"].is_null() && r["result"]["warnings"].to_string().contains("scaled to nothing"), "{r}");
    let far = json!({"mesh":0,"translation":[1e30,0,0]});
    let all = doc(json!([far, {"mesh":0,"translation":[1e30,0,0],"children":[2]}, {"camera":9}]), json!([0, 1]));
    let e = err(&mut s, json!({"op":"import_gltf","data":all}));
    assert_eq!(e["code"], "import", "{e}");
    assert!(e.to_string().contains("scaled to nothing or placed out of range"), "{e}");
    // One mesh under an empty: the reply is about the mesh.
    let one = doc(json!([{"name":"r","children":[1]}, {"name":"m","mesh":0}]), json!([0]));
    let mut t = Session::new();
    assert_eq!(ok(&mut t, json!({"op":"import_gltf","data":one}))["object"], "m");
}

// ----- 3: every copy built only within the budget ------------------------

#[test]
fn instance_sets_are_built_within_the_budget() {
    let mut s = rocks(500);
    ok(&mut s, json!({"op":"set_limits","max_faces":1000,"max_total_faces":2000}));
    for op in ["export_stl", "export_obj", "export_ply", "export_3mf"] {
        let e = err(&mut s, json!({"op":op}));
        assert_eq!(e["code"], "budget_exceeded", "{op}: {e}");
    }
    assert!(s.preview_buffers("rocks", false).is_none());
    assert!(s.cage_preview_buffers("rocks", true).is_none());
    assert!(s.preview_buffers("rock", false).is_some());
    // Stored once in glTF: nothing is built.
    ok(&mut s, json!({"op":"export_glb"}));
    let e = err(&mut s, json!({"op":"set_origin","object":"rocks","to":"centroid"}));
    assert_eq!(e["code"], "budget_exceeded", "{e}");
}

#[test]
fn nodes_mode_has_a_node_limit() {
    let mut s = rocks(100_000);
    let e = err(&mut s, json!({"op":"export_glb"}));
    assert_eq!((&e["code"], &e["field"]), (&json!("invalid_argument"), &json!("instancing")), "{e}");
    ok(&mut s, json!({"op":"export_glb","instancing":"gpu"}));
}

// ----- 4: scaled to nothing ----------------------------------------------

#[test]
fn a_transform_scaled_to_nothing_is_refused() {
    let mut s = Session::new();
    bx(&mut s, "a", [1.0; 3], [0.0; 3]);
    bx(&mut s, "kid", [1.0; 3], [2.0, 0.0, 0.0]);
    ok(&mut s, json!({"op":"collection","name":"c","objects":"a"}));
    ok(&mut s, json!({"op":"parent","objects":"kid","to":"a"}));
    let small = json!({"op":"transform","object":"a","target":"object","scale":1e-12,"pivot":"origin"});
    let mut refused = None;
    for _ in 0..10 {
        let before = s.objects().to_vec();
        let out = run(&mut s, small.clone());
        if out["ok"] == false {
            assert!(before.iter().zip(s.objects()).all(|(a, b)| a.mesh == b.mesh && a.node == b.node));
            refused = Some(out["error"]["code"].clone());
            break;
        }
    }
    assert_eq!(refused, Some(json!("invalid_argument")));
    // What is left still moves.
    ok(&mut s, json!({"op":"set_transform","object":"a","translate":[1,0,0]}));
    ok(&mut s, json!({"op":"unparent","objects":"kid"}));
    ok(&mut s, json!({"op":"duplicate","object":"a","name":"l","linked":true}));
    ok(&mut s, json!({"op":"subdivide","object":"l"}));
    ok(&mut s, json!({"op":"set_origin","object":"l","to":"world"}));
}

// ----- 5: skeletons move with their mesh ---------------------------------

#[cfg(feature = "weights")]
/// A box column bound to a two-joint rig, with an action.
fn leg() -> Session {
    let mut s = Session::new();
    bx(&mut s, "leg", [0.4, 2.0, 0.4], [0.0, 1.0, 0.0]);
    ok(&mut s, json!({"op":"subdivide","object":"leg","levels":2}));
    ok(&mut s, json!({"op":"auto_weights","objects":["leg"],"skeleton":"rig","joints":[
        {"name":"hip","head":[0,0,0]},
        {"name":"knee","parent":"hip","head":[0,1,0],"tail":[0,2,0]}
    ]}));
    for (t, a, y) in [(0.0, 0, 0.0), (1.0, 70, 0.3)] {
        ok(&mut s, json!({"op":"keyframe","action":"kick","object":"leg","time":t,
            "joints":{"knee":{"euler":[a,0,0]},"hip":{"translation":[0,y,0]}}}));
    }
    s
}

#[cfg(feature = "weights")]
/// The mesh the exported file shows at 1 s, read back.
fn exported_pose(s: &mut Session) -> Vec<Point3> {
    let r = ok(s, json!({"op":"export_glb","objects":["leg"]}));
    let mut t = Session::new();
    ok(&mut t, json!({"op":"import_gltf","data":r["glb_base64"],"name":"leg"}));
    ok(&mut t, json!({"op":"sample_action","action":"kick","time":1}));
    let mut p = t.display_mesh("leg").unwrap().positions().to_vec();
    p.sort_by(|a, b| a.partial_cmp(b).unwrap());
    p
}

/// `p` moved by `a`, sorted.
fn moved(p: &[Point3], a: &crate::scene_graph::Affine) -> Vec<Point3> {
    let mut q: Vec<Point3> = p.iter().map(|&x| a.point(x)).collect();
    q.sort_by(|a, b| a.partial_cmp(b).unwrap());
    q
}

/// Every point of `p` has one of `q` within `tol`.
fn same_cloud(p: &[Point3], q: &[Point3], tol: f32) {
    assert_eq!(p.len(), q.len());
    let far = p
        .iter()
        .map(|a| q.iter().map(|b| crate::math::length(crate::math::sub(*a, *b))).fold(f32::MAX, f32::min))
        .fold(0.0, f32::max);
    assert!(far < tol, "{far}");
}

#[cfg(feature = "weights")]
#[test]
fn a_skeleton_moves_with_the_parent_of_its_mesh() {
    for direct in [false, true] {
        let mut s = leg();
        let was = exported_pose(&mut s);
        let who = if direct {
            "leg"
        } else {
            ok(&mut s, json!({"op":"add_empty","name":"e"}));
            ok(&mut s, json!({"op":"parent","objects":"leg","to":"e"}));
            "e"
        };
        let rig = s.skeleton("rig").unwrap().clone();
        ok(&mut s, json!({"op":"set_transform","object":who,"translate":[3,0,1],"rotate_deg":[0,90,0],"scale":2}));
        let a = s.object(who).unwrap().frame();
        same_cloud(&exported_pose(&mut s), &moved(&was, &a), 1e-4);
        ok(&mut s, json!({"op":"undo"}));
        assert_eq!(*s.skeleton("rig").unwrap(), rig);
        ok(&mut s, json!({"op":"redo"}));
        same_cloud(&exported_pose(&mut s), &moved(&was, &a), 1e-4);
    }
}

#[cfg(feature = "weights")]
#[test]
fn a_skeleton_something_else_uses_is_not_moved() {
    let mut s = leg();
    ok(&mut s, json!({"op":"duplicate","object":"leg","name":"sock"}));
    ok(&mut s, json!({"op":"add_empty","name":"e"}));
    ok(&mut s, json!({"op":"parent","objects":"leg","to":"e"}));
    for cmd in [
        json!({"op":"transform","object":"e","translate":[1,0,0]}),
        json!({"op":"set_transform","object":"e","translate":[1,0,0]}),
        json!({"op":"set_transform","object":"leg","translate":[1,0,0]}),
    ] {
        let e = err(&mut s, cmd);
        assert_eq!(e["code"], "invalid_argument", "{e}");
        assert!(e.to_string().contains("sock") && e.to_string().contains("rig"), "{e}");
    }
    // Both under the parent: the rig moves once.
    let was = exported_pose(&mut s);
    ok(&mut s, json!({"op":"parent","objects":"sock","to":"e"}));
    let e = err(&mut s, json!({"op":"set_transform","object":"e","scale":[1,2,1]}));
    assert!(e.to_string().contains("evenly"), "{e}");
    ok(&mut s, json!({"op":"set_transform","object":"e","translate":[1,2,0]}));
    let a = s.object("e").unwrap().frame();
    same_cloud(&exported_pose(&mut s), &moved(&was, &a), 1e-4);
}

// ----- 7: every field that names an object -------------------------------

#[cfg(feature = "cloth")]
#[test]
fn linked_objects_are_read_wherever_they_are_named() {
    // A linked copy as the shape of a key.
    let mut s = Session::new();
    bx(&mut s, "a", [1.0; 3], [0.0; 3]);
    ok(&mut s, json!({"op":"duplicate","object":"a","name":"src"}));
    ok(&mut s, json!({"op":"duplicate","object":"src","name":"up","linked":true,"translate":[0,1,0]}));
    let r = ok(&mut s, json!({"op":"shape_key_add","object":"a","name":"k","from_object":"up"}));
    assert!((r["shape_keys"]["keys"][0]["max_offset"].as_f64().unwrap() - 1.0).abs() < 1e-5, "{r}");
    // As the rest shape and the collider of a cloth.
    ok(&mut s, json!({"op":"create_primitive","kind":"grid","name":"cloth","nx":6,"ny":6}));
    ok(&mut s, json!({"op":"duplicate","object":"cloth","name":"rest0"}));
    ok(&mut s, json!({"op":"duplicate","object":"rest0","name":"rest","linked":true}));
    ok(&mut s, json!({"op":"cloth_simulate","object":"cloth","rest_object":"rest","colliders":["up"],
        "pin":{"vertices":[0,6]},"frames":2,"until_rest":false}));
    // An empty where a mesh is needed is refused by name.
    ok(&mut s, json!({"op":"add_empty","name":"e"}));
    let e = err(&mut s, json!({"op":"shape_key_add","object":"a","name":"k2","from_object":"e"}));
    assert_eq!(e["field"], "from_object", "{e}");
}

#[test]
fn hair_reads_a_linked_surface() {
    let build = |linked: bool| {
        let mut s = Session::new();
        ok(&mut s, json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","segments":24,"rings":12}));
        ok(&mut s, json!({"op":"hair_generate","object":"ball","name":"guides","count":40,"length":0.2,"points":5,"seed":2}));
        if linked {
            ok(&mut s, json!({"op":"duplicate","object":"ball","name":"ball2","linked":true,"translate":[3,0,0]}));
        }
        ok(&mut s, json!({"op":"hair_cards","object":"guides","name":"cards","cards":[10]}));
        s.object("cards_lod0").unwrap().mesh.clone()
    };
    assert!(build(false) == build(true), "the cards turn as on the unlinked surface");
}

/// Walks the command schema: a string field either is known not to name an
/// object (below), or `named_objects` finds it. A new field has to be put
/// on one side.
#[test]
fn every_field_naming_an_object_is_known() {
    const OTHER: &[&str] = &[
        "name", "path", "image", "layer", "from_uv", "include", "text", "font", "uri", "preset",
        "material", "height_image", "skeleton", "exclude_joints", "lock", "group", "relative_to",
        "rename", "new_name", "action", "length_group", "tag", "vertex_group", "field",
        "paint_group", "axes", "joint",
        // Colours of `animal`.
        "coat", "coat2", "eye_color",
        // Curve objects: the op says itself when one is something else.
        "curve", "taper", "profile_object",
    ];
    // Read by the op itself, or a name of something else.
    const OTHER_IN: &[(&str, &str)] = &[("add_empty", "parent"), ("vertex_group_rename", "to"), ("vehicle", "color")];
    let mut missing = Vec::new();
    let mut check = |op: &str, f: &schema::Field, cmd: &dyn Fn(Value) -> Value| {
        if !f.ty.starts_with("string") {
            return;
        }
        let known_other = !f.enum_values.is_empty() || OTHER.contains(&f.name) || OTHER_IN.contains(&(op, f.name));
        let v = if f.ty == "string[]" { json!(["zz"]) } else { json!("zz") };
        // An enum cannot hold another word.
        let Ok(c) = serde_json::from_value::<Command>(cmd(v)) else {
            assert!(known_other, "{op}.{}: the example with a name does not parse", f.name);
            return;
        };
        let found = super::scene_cmd::named_objects(&c).contains(&(f.name.to_string(), "zz".into()));
        if found == known_other {
            missing.push(format!("{op}.{}", f.name));
        }
    };
    for spec in schema::OPS {
        let ex: Value = serde_json::from_str(spec.example).unwrap();
        for f in spec.fields {
            check(spec.op, f, &|v| {
                let mut c = ex.clone();
                c[f.name] = v;
                c
            });
        }
    }
    for spec in schema::MODIFIER_TYPES {
        let ex: Value = serde_json::from_str(spec.example).unwrap();
        for f in spec.fields {
            check(spec.ty, f, &|v| {
                let mut m = ex.clone();
                m[f.name] = v;
                json!({"op":"add_modifier","object":"a","modifier":m})
            });
        }
    }
    let c: Command = serde_json::from_value(json!({"op":"cloth_simulate","object":"a","colliders":["b"],
        "collider_motion":[{"object":"zz","keys":[{"frame":0}]}]})).unwrap();
    if !super::scene_cmd::named_objects(&c).contains(&("object".into(), "zz".into())) {
        missing.push("cloth_simulate.collider_motion.object".into());
    }
    assert!(missing.is_empty(), "wrong side: {missing:?}");
}

/// Names that only look like an object are left alone.
#[test]
fn words_are_not_object_names() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"add_empty","name":"object"}));
    bx(&mut s, "a", [1.0; 3], [0.0; 3]);
    ok(&mut s, json!({"op":"transform","object":"a","target":"object","translate":[1,0,0]}));
}

// ----- 8: sets too large to read are named -------------------------------

#[cfg(feature = "bake")]
#[test]
fn scene_wide_reads_say_what_they_left_out() {
    let mut s = rocks(500);
    ok(&mut s, json!({"op":"set_limits","max_faces":1000}));
    let r = ok(&mut s, json!({"op":"check_contacts"}));
    assert!(r["warnings"].to_string().contains("'rocks' is a set of instances"), "{r}");
    let r = ok(&mut s, json!({"op":"bake_ao","object":"ground","size":16,"samples":4}));
    assert!(r["warnings"].to_string().contains("'rocks' is a set of instances"), "{r}");
    let e = err(&mut s, json!({"op":"bake_ao","object":"ground","size":16,"samples":4,"occluders":["rocks"]}));
    assert_eq!(e["code"], "budget_exceeded", "{e}");
}

// ----- 6: OBJ names -------------------------------------------------------

#[test]
fn obj_names_match_their_library_and_stay_distinct() {
    let mut s = Session::new();
    bx(&mut s, "a b", [1.0; 3], [0.0; 3]);
    bx(&mut s, "a_b", [1.0; 3], [2.0, 0.0, 0.0]);
    ok(&mut s, json!({"op":"set_material","object":"a b","target":"object","name":"red","color":[1,0,0,1]}));
    let r = ok(&mut s, json!({"op":"export_obj","path":"out/my chair.obj"}));
    let text = String::from_utf8(base64::decode(r["file_base64"].as_str().unwrap()).unwrap()).unwrap();
    let lib = text.lines().find_map(|l| l.strip_prefix("mtllib ")).unwrap();
    assert!(!lib.contains(' '), "{lib}");
    assert_eq!(r["mtl_name"], lib, "{r}");
    let names: Vec<&str> = text.lines().filter_map(|l| l.strip_prefix("o ")).collect();
    assert_eq!(names.len(), 2);
    assert_ne!(names[0], names[1]);
}

// ----- second review ------------------------------------------------------

/// 20 linked cubes, each turned 45 degrees about Z, under an empty scaled
/// 3 x 1 x 1 (so each is sheared), with room for 50 faces.
fn sheared_copies() -> (Session, Vec<String>) {
    let mut s = Session::new();
    bx(&mut s, "c0", [1.0; 3], [0.0; 3]);
    for k in 1..20 {
        ok(&mut s, json!({"op":"duplicate","object":"c0","name":format!("c{k}"),"linked":true,"translate":[0, 0.5 * k as f32, 0]}));
    }
    let names: Vec<String> = (0..20).map(|k| format!("c{k}")).collect();
    for n in &names {
        ok(&mut s, json!({"op":"set_transform","object":n,"rotate_deg":[0,0,45]}));
    }
    ok(&mut s, json!({"op":"add_empty","name":"wide"}));
    ok(&mut s, json!({"op":"parent","objects":names,"to":"wide"}));
    ok(&mut s, json!({"op":"set_transform","object":"wide","scale":[3,1,1]}));
    ok(&mut s, json!({"op":"set_limits","max_total_faces":50}));
    (s, names)
}

#[test]
fn sheared_copies_are_written_out_within_the_budget() {
    let (mut s, names) = sheared_copies();
    let e = err(&mut s, json!({"op":"export_glb","objects":names}));
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(e["estimated_faces"], 120, "{e}");
    assert!(e["hint"].as_str().unwrap().contains("set_limits"), "{e}");
    // Eight of them fit (48 faces), and all do without the shear.
    ok(&mut s, json!({"op":"export_glb","objects":names[..8]}));
    ok(&mut s, json!({"op":"set_transform","object":"wide","scale":[3,3,3]}));
    ok(&mut s, json!({"op":"export_glb","objects":names}));
}

#[cfg(feature = "bake")]
#[test]
fn left_out_linked_copies_are_not_read() {
    let (mut s, names) = sheared_copies();
    let before = s.objects().to_vec();
    for (cmd, key) in [
        (json!({"op":"check_contacts"}), "contacts"),
        (json!({"op":"bake_ao","object":"c0","size":16,"samples":4}), ""),
    ] {
        let mut r = ok(&mut s, cmd);
        let w = r["warnings"].to_string();
        let left: Vec<&String> = names.iter().filter(|n| w.contains(&format!("'{n}' is a linked copy"))).collect();
        assert_eq!(left.len(), 12, "{w}");
        r.as_object_mut().unwrap().remove("warnings");
        if !key.is_empty() {
            let rest = r[key].to_string();
            assert!(rest.contains("\"c1\""), "{r}");
            for n in left {
                assert!(!r.to_string().contains(&format!("\"{n}\"")), "{n} was read: {rest}");
            }
        }
        for (a, b) in before.iter().zip(s.objects()) {
            assert!(a.node == b.node && b.mesh.num_faces() == 0, "{} changed", a.name);
        }
        if key.is_empty() {
            ok(&mut s, json!({"op":"undo"}));
        }
    }
}

/// `name` as shown at `t` in `action`, sorted.
fn shown(s: &mut Session, name: &str, action: &str, t: f32) -> Vec<Point3> {
    ok(s, json!({"op":"sample_action","action":action,"time":t}));
    let mut p = s.display_mesh(name).unwrap().positions().to_vec();
    p.sort_by(|a, b| a.partial_cmp(b).unwrap());
    p
}

fn mean(p: &[Point3]) -> Point3 {
    [0, 1, 2].map(|k| p.iter().map(|x| x[k]).sum::<f32>() / p.len() as f32)
}

/// Exports the scene (`objects`: some of it) and reads it back.
fn reread(s: &mut Session, objects: Option<&[&str]>) -> Session {
    let mut cmd = json!({"op":"export_glb"});
    if let Some(o) = objects {
        cmd["objects"] = json!(o);
    }
    let r = ok(s, cmd);
    let mut t = Session::new();
    ok(&mut t, json!({"op":"import_gltf","data":r["glb_base64"]}));
    t
}

/// A cube at `center` that turns 90 degrees about Y (and rises and grows).
fn turning(center: [f32; 3], also: bool) -> Session {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"add_empty","name":"pivot"}));
    bx(&mut s, "cube", [1.0, 2.0, 3.0], center);
    ok(&mut s, json!({"op":"parent","objects":"cube","to":"pivot"}));
    key(&mut s, "cube", "spin", also);
    s
}

fn key(s: &mut Session, object: &str, action: &str, also: bool) {
    let mut keys = [json!({"euler":[0,0,0]}), json!({"euler":[0,90,0]})];
    if also {
        for (k, t) in keys.iter_mut().zip([0.0, 2.0]) {
            k["translation"] = json!([0, t, 0]);
            k["scale"] = json!([1.0 + t / 2.0, 1, 1]);
        }
    }
    for (k, x) in keys.into_iter().enumerate() {
        ok(s, json!({"op":"keyframe","action":action,"object":object,"time":k,"transform":x}));
    }
}

#[test]
fn a_moved_parent_carries_its_childs_animation() {
    let mut s = turning([0.0; 3], false);
    ok(&mut s, json!({"op":"set_transform","object":"pivot","translate":[10,0,0]}));
    for t in [0.0, 0.25, 0.5, 1.0] {
        same_cloud(&[mean(&shown(&mut s, "cube", "spin", t))], &[[10.0, 0.0, 0.0]], 1e-4);
    }
    // The file shows the same, with the parent and without.
    for objects in [None, Some(&["cube"][..])] {
        let mut r = reread(&mut s, objects);
        for t in [0.0, 0.25, 0.5, 1.0] {
            let p = shown(&mut r, "cube", "spin", t);
            same_cloud(&[mean(&p)], &[[10.0, 0.0, 0.0]], 1e-4);
            same_cloud(&p, &shown(&mut s, "cube", "spin", t), 1e-4);
        }
    }
    // Undo takes the keys back too.
    let mut s = turning([0.0; 3], false);
    let was = shown(&mut s, "cube", "spin", 0.5);
    ok(&mut s, json!({"op":"set_transform","object":"pivot","translate":[10,0,0]}));
    let now = shown(&mut s, "cube", "spin", 0.5);
    ok(&mut s, json!({"op":"undo"}));
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(shown(&mut s, "cube", "spin", 0.5), was);
    ok(&mut s, json!({"op":"undo"}));
    ok(&mut s, json!({"op":"set_transform","object":"pivot","translate":[10,0,0]}));
    assert_eq!(shown(&mut s, "cube", "spin", 0.5), now);
}

#[test]
fn every_whole_move_carries_object_keys() {
    use super::scene_cmd::trs_affine;
    let turn = trs_affine([1.0, 2.0, 3.0], [20.0, 30.0, 40.0], [2.0; 3]);
    let set = |o: &str| json!({"op":"set_transform","object":o,"translate":[1,2,3],"rotate_deg":[20,30,40],"scale":2});
    let frame = |s: &Session| s.object("cube").unwrap().frame();
    let empty = json!({"op":"add_empty","name":"far","translate":[1,2,3],"rotate_deg":[20,30,40],"scale":2});
    let cases: Vec<(&str, Vec<Value>, Vec<Value>)> = vec![
        ("parent moved", vec![], vec![set("pivot")]),
        ("itself", vec![], vec![set("cube")]),
        ("twice", vec![], vec![set("cube"), set("pivot")]),
        ("transform of the parent", vec![], vec![json!({"op":"transform","object":"pivot","translate":[4,0,0],"rotate_deg":[0,0,50]})]),
        ("transform of itself", vec![], vec![json!({"op":"transform","object":"cube","target":"object","translate":[4,0,0],"rotate_deg":[0,0,50],"pivot":[1,1,1]})]),
        ("parent", vec![empty.clone()], vec![json!({"op":"parent","objects":"cube","to":"far","keep_world":false})]),
        ("parent in place", vec![empty], vec![json!({"op":"parent","objects":"cube","to":"far"})]),
        ("unparent", vec![set("pivot")], vec![json!({"op":"unparent","objects":"cube","keep_world":false})]),
        ("origin", vec![], vec![json!({"op":"set_origin","object":"cube","to":"centroid"})]),
    ];
    for (what, before, cmds) in cases {
        let mut s = turning([1.5, 0.5, -1.0], true);
        for c in before {
            ok(&mut s, c);
        }
        let was: Vec<_> = [0.0, 0.3, 1.0].map(|t| shown(&mut s, "cube", "spin", t)).to_vec();
        let old = frame(&s);
        for c in cmds {
            ok(&mut s, c);
        }
        let a = if what == "origin" {
            crate::scene_graph::Affine::IDENTITY
        } else {
            frame(&s).mul(&old.inverse().unwrap())
        };
        if what == "parent moved" {
            assert!((a.t[0] - turn.t[0]).abs() < 1e-9, "{a:?}");
        }
        let mut r = reread(&mut s, None);
        for (t, p) in [0.0, 0.3, 1.0].into_iter().zip(&was) {
            let want = moved(p, &a);
            let have = shown(&mut s, "cube", "spin", t);
            assert!(want.iter().zip(&have).all(|(a, b)| a.iter().zip(b).all(|(x, y)| x.is_finite() && y.is_finite())));
            same_cloud(&want, &have, 1e-3);
            same_cloud(&want, &shown(&mut r, "cube", "spin", t), 1e-3);
        }
        // A pose shown while it moves comes along too: nothing is resampled.
        let mut s2 = turning([1.5, 0.5, -1.0], true);
        let p = shown(&mut s2, "cube", "spin", 0.3);
        ok(&mut s2, set("pivot"));
        let mut q = s2.display_mesh("cube").unwrap().positions().to_vec();
        q.sort_by(|a, b| a.partial_cmp(b).unwrap());
        same_cloud(&moved(&p, &turn), &q, 1e-3);
    }
}

/// `transform` of a whole object takes its keys along, also of one that no
/// scene command has touched.
#[test]
fn transform_always_carries_the_keys() {
    let mut s = Session::new();
    bx(&mut s, "cube", [1.0; 3], [0.0; 3]);
    key(&mut s, "cube", "spin", false);
    ok(&mut s, json!({"op":"transform","object":"cube","target":"object","translate":[3,0,0]}));
    assert!(s.object("cube").unwrap().node().is_none());
    let now = shown(&mut s, "cube", "spin", 0.4);
    same_cloud(&[mean(&now)], &[[3.0, 0.0, 0.0]], 1e-5);
    same_cloud(&now, &shown(&mut reread(&mut s, None), "cube", "spin", 0.4), 1e-5);
    // The same after a scene command.
    ok(&mut s, json!({"op":"collection","name":"c","objects":"cube"}));
    ok(&mut s, json!({"op":"transform","object":"cube","target":"object","translate":[3,0,0]}));
    same_cloud(&[mean(&shown(&mut s, "cube", "spin", 1.0))], &[[6.0, 0.0, 0.0]], 1e-5);
}

/// Wheels that share a mesh and turn on their own, as other tools write
/// them: each keeps its place, its parent and its motion.
#[test]
fn animated_nodes_away_from_the_origin_are_read() {
    let bin: Vec<u8> = [0f32, 0., 0., 1., 0., 0., 0., 1., 0., 0., 1., 0., 0., 0., 1., 0., std::f32::consts::FRAC_1_SQRT_2, 0., std::f32::consts::FRAC_1_SQRT_2]
        .iter()
        .flat_map(|x| x.to_le_bytes())
        .collect();
    let file = |car: Value, wheels: [Value; 2]| {
        pack(
            &json!({
                "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
                "nodes":[car, wheels[0], wheels[1]],
                "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
                "animations":[{"name":"roll","samplers":[{"input":1,"output":2}],"channels":[
                    {"sampler":0,"target":{"node":1,"path":"rotation"}},{"sampler":0,"target":{"node":2,"path":"rotation"}}]}],
                "accessors":[
                    {"componentType":5126,"type":"VEC3","count":3,"bufferView":0,"min":[0,0,0],"max":[1,1,0]},
                    {"componentType":5126,"type":"SCALAR","count":2,"bufferView":1,"min":[0],"max":[1]},
                    {"componentType":5126,"type":"VEC4","count":2,"bufferView":2}],
                "bufferViews":[{"buffer":0,"byteLength":36},{"buffer":0,"byteOffset":36,"byteLength":8},{"buffer":0,"byteOffset":44,"byteLength":32}],
                "buffers":[{"byteLength":76}]
            }),
            &bin,
        )
    };
    let car = json!({"name":"car","children":[1,2],"translation":[10,0,0]});
    let wheel = |k: usize, x: f32| json!({"name":format!("wheel{k}"),"mesh":0,"translation":[x,1,0]});
    let mut s = Session::new();
    ok(&mut s, json!({"op":"import_gltf","data":file(car.clone(), [wheel(0, 1.0), wheel(1, -1.0)])}));
    for (n, x) in [("wheel0", 11.0), ("wheel1", 9.0)] {
        // 90 degrees about Y: x goes to -z.
        let want = [[x, 1.0, 0.0], [x, 1.0, -1.0], [x, 2.0, 0.0]];
        same_cloud(&want, &shown(&mut s, n, "roll", 1.0), 1e-5);
        assert_eq!(node(&mut s, n)["parent"], "car");
    }
    // The car drives off.
    ok(&mut s, json!({"op":"transform","object":"car","translate":[0,0,5]}));
    same_cloud(&[[11.0, 1.0, 5.0], [11.0, 1.0, 4.0], [11.0, 2.0, 5.0]], &shown(&mut s, "wheel0", "roll", 1.0), 1e-5);
    same_cloud(&shown(&mut s, "wheel1", "roll", 0.4), &shown(&mut reread(&mut s, None), "wheel1", "roll", 0.4), 1e-5);
    // Stretched: the keys are left out, and it says so.
    let mut flat = wheel(0, 1.0);
    flat["scale"] = json!([1, 2, 1]);
    let r = ok(&mut Session::new(), json!({"op":"import_gltf","data":file(car, [flat, wheel(1, 0.0)])}));
    assert!(r["warnings"].to_string().contains("channel"), "{r}");
}

#[test]
fn a_linked_copy_carries_its_keys() {
    let mut s = Session::new();
    bx(&mut s, "a", [1.0, 2.0, 3.0], [0.0; 3]);
    ok(&mut s, json!({"op":"duplicate","object":"a","name":"b","linked":true,"translate":[3,0,0]}));
    key(&mut s, "b", "spin", true);
    let was = shown(&mut s, "b", "spin", 0.5);
    let t = json!({"op":"transform","object":"b","translate":[0,0,7],"rotate_deg":[0,0,30],"pivot":[0,0,0]});
    ok(&mut s, t);
    let a = super::scene_cmd::trs_affine([0.0, 0.0, 7.0], [0.0, 0.0, 30.0], [1.0; 3]);
    let now = shown(&mut s, "b", "spin", 0.5);
    same_cloud(&moved(&was, &a), &now, 1e-4);
    let mut r = reread(&mut s, None);
    same_cloud(&now, &shown(&mut r, "b", "spin", 0.5), 1e-4);
    same_cloud(&shown(&mut s, "a", "spin", 0.5), &shown(&mut r, "a", "spin", 0.5), 1e-4);
}

#[test]
fn an_animated_set_is_shown_and_written_in_place() {
    let mut s = rocks(5);
    key(&mut s, "rocks", "spin", false);
    let was = shown(&mut s, "rocks", "spin", 1.0);
    assert_eq!(was.len(), 40);
    ok(&mut s, json!({"op":"set_transform","object":"rocks","translate":[4,1,0],"rotate_deg":[10,20,30],"scale":2}));
    let a = super::scene_cmd::trs_affine([4.0, 1.0, 0.0], [10.0, 20.0, 30.0], [2.0; 3]);
    same_cloud(&moved(&was, &a), &shown(&mut s, "rocks", "spin", 1.0), 1e-4);
    // The file keeps the set, its place and its motion, both ways.
    for how in ["nodes", "gpu"] {
        let r = ok(&mut s, json!({"op":"export_glb","instancing":how}));
        assert!(!r["warnings"].to_string().contains("left out"), "{how}: {r}");
        let mut t = Session::new();
        // A name taken already: the set gets another.
        bx(&mut t, "rocks", [1.0; 3], [0.0; 3]);
        let i = ok(&mut t, json!({"op":"import_gltf","data":r["glb_base64"]}));
        assert!(!i["warnings"].to_string().contains("channel"), "{how}: {i}");
        let set = t.objects().iter().find(|o| matches!(o.shared(), Some((_, Some(_))))).unwrap().name.clone();
        same_cloud(&moved(&was, &a), &shown(&mut t, &set, "spin", 1.0), 1e-4);
    }
}

#[test]
fn a_stretched_animated_set_says_what_the_file_loses() {
    let mut s = rocks(5);
    ok(&mut s, json!({"op":"set_transform","object":"rocks","scale":[3,1,1]}));
    // As it stands, the node holds the stretch.
    let r = ok(&mut s, json!({"op":"export_glb"}));
    assert!(!r["warnings"].to_string().contains("sheared"), "{r}");
    key(&mut s, "rocks", "spin", false);
    let r = ok(&mut s, json!({"op":"export_glb"}));
    assert!(r["warnings"].to_string().contains("'rocks' is sheared"), "{r}");
}

/// A cube that turns in place at x = 3, as a file.
fn turning_file() -> String {
    let mut s = turning([0.0; 3], false);
    ok(&mut s, json!({"op":"set_transform","object":"cube","translate":[3,0,0]}));
    ok(&mut s, json!({"op":"export_glb","objects":["cube"]}))["glb_base64"].as_str().unwrap().to_string()
}

#[test]
fn a_new_object_does_not_get_a_deleted_ones_keys() {
    let data = turning_file();
    let mut s = Session::new();
    ok(&mut s, json!({"op":"import_gltf","data":data}));
    ok(&mut s, json!({"op":"set_transform","object":"cube","translate":[20,0,0],"rotate_deg":[0,0,90]}));
    let before = shown(&mut s, "cube", "spin", 0.5);
    let r = ok(&mut s, json!({"op":"delete_object","object":"cube"}));
    assert!(r["warnings"].to_string().contains("keys"), "{r}");
    // Undo brings the object back with its motion.
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(shown(&mut s, "cube", "spin", 0.5), before);
    ok(&mut s, json!({"op":"delete_object","object":"cube"}));
    let r = ok(&mut s, json!({"op":"import_gltf","data":data}));
    let action = r["action"]["name"].as_str().unwrap().to_string();
    for t in [0.3, 1.0] {
        same_cloud(&[mean(&shown(&mut s, "cube", &action, t))], &[[3.0, 0.0, 0.0]], 1e-4);
    }
    ok(&mut s, json!({"op":"set_transform","object":"cube","translate":[0,5,0]}));
    let mut r = reread(&mut s, None);
    for t in [0.0, 0.3, 1.0] {
        let p = shown(&mut s, "cube", &action, t);
        same_cloud(&[mean(&p)], &[[0.0, 5.0, 0.0]], 1e-4);
        same_cloud(&p, &shown(&mut r, "cube", &action, t), 1e-4);
    }
    // New keys on a new object act about the scene origin.
    ok(&mut s, json!({"op":"delete_object","object":"cube"}));
    bx(&mut s, "cube", [1.0; 3], [2.0, 0.0, 0.0]);
    let r = ok(&mut s, json!({"op":"keyframe","action":"new","object":"cube","time":0,"transform":{"euler":[0,90,0]}}));
    assert!(!r["warnings"].to_string().contains("they act about"), "{r}");
    same_cloud(&[mean(&shown(&mut s, "cube", "new", 0.0))], &[[0.0, 0.0, -2.0]], 1e-4);
}

#[test]
fn splitting_off_an_imported_copy_is_within_the_budget() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"import_gltf","data":wheels()}));
    ok(&mut s, json!({"op":"set_limits","max_total_faces":20}));
    let was = shared_ptr(&s, "w1");
    let mats = (s.object("w1").unwrap().shared().unwrap().0.mesh.clone(), s.materials.len());
    for cmd in [
        json!({"op":"set_material","object":"w1","name":"red","color":[1,0,0,1]}),
        json!({"op":"add_modifier","object":"w1","modifier":{"type":"mirror","axis":"x"}}),
    ] {
        let e = err(&mut s, cmd);
        assert_eq!(e["code"], "budget_exceeded", "{e}");
        assert_eq!(e["limit_kind"], "total", "{e}");
        assert_eq!(shared_ptr(&s, "w1"), was, "still linked");
        assert!((&s.object("w1").unwrap().shared().unwrap().0.mesh, s.materials.len()) == (&mats.0, mats.1));
    }
    let e = err(&mut s, json!({"op":"set_material","object":"w1","name":"red","color":[1,0,0,1]}));
    assert_eq!(e["estimated_faces"], 24, "{e}");
    // All at once stays within it, and so does a read.
    ok(&mut s, json!({"op":"set_linked_edit","object":"w1","on_edit":"all"}));
    ok(&mut s, json!({"op":"set_material","object":"w1","name":"red","color":[1,0,0,1]}));
    ok(&mut s, json!({"op":"set_limits","max_total_faces":24}));
    ok(&mut s, json!({"op":"set_linked_edit","object":"w1","on_edit":"single_user"}));
    ok(&mut s, json!({"op":"set_material","object":"w1","name":"blue","color":[0,0,1,1]}));
}

#[cfg(all(feature = "bake", feature = "uv"))]
#[test]
fn a_left_out_copy_gets_no_lightmap() {
    let mut s = Session::new();
    bx(&mut s, "c0", [1.0; 3], [0.0; 3]);
    ok(&mut s, json!({"op":"uv_lightmap","object":"c0"}));
    ok(&mut s, json!({"op":"duplicate","object":"c0","name":"c1","linked":true,"translate":[3,0,0]}));
    ok(&mut s, json!({"op":"set_limits","max_total_faces":8}));
    let sun = json!([{"type":"sun","direction":[0,-1,0]}]);
    let r = ok(&mut s, json!({"op":"bake_lightmap","size":16,"samples":2,"lights":sun}));
    assert!(r["warnings"].to_string().contains("'c1' is a linked copy"), "{r}");
    let images = ok(&mut s, json!({"op":"query"})).to_string();
    assert!(!r.to_string().contains("c1_lightmap") && !images.contains("c1_lightmap"), "{r}");
    assert!(r.to_string().contains("c0_lightmap"), "{r}");
    let e = err(&mut s, json!({"op":"bake_lightmap","objects":["c0","c1"],"size":16,"samples":2,"lights":sun}));
    assert!(e["code"] == "budget_exceeded" && e.to_string().contains("'c1'"), "{e}");
}

#[test]
fn an_uneven_move_of_turning_keys_is_refused() {
    let mut s = turning([0.0; 3], false);
    for cmd in [
        json!({"op":"set_transform","object":"pivot","scale":[2,1,1]}),
        json!({"op":"set_transform","object":"pivot","scale":[-1,1,1]}),
    ] {
        let e = err(&mut s, cmd);
        assert!(e.to_string().contains("'cube'") && e.to_string().contains("'spin'"), "{e}");
    }
    // Keys that only move it can be stretched.
    let mut s = Session::new();
    ok(&mut s, json!({"op":"add_empty","name":"pivot"}));
    bx(&mut s, "cube", [1.0; 3], [0.0; 3]);
    ok(&mut s, json!({"op":"parent","objects":"cube","to":"pivot"}));
    for (t, i) in [(0, "cubic"), (1, "cubic"), (2, "cubic")] {
        ok(&mut s, json!({"op":"keyframe","action":"slide","object":"cube","time":t,"interpolation":i,"transform":{"translation":[t * t, t, 0]}}));
    }
    let was = shown(&mut s, "cube", "slide", 1.3);
    ok(&mut s, json!({"op":"set_transform","object":"pivot","scale":[2,1,1],"translate":[0,0,4]}));
    let a = super::scene_cmd::trs_affine([0.0, 0.0, 4.0], [0.0; 3], [2.0, 1.0, 1.0]);
    let now = shown(&mut s, "cube", "slide", 1.3);
    same_cloud(&moved(&was, &a), &now, 1e-4);
    // Turns added now act about where it was moved to.
    ok(&mut s, json!({"op":"keyframe","action":"turn","object":"cube","time":0,"transform":{"euler":[0,90,0]}}));
    same_cloud(&[mean(&shown(&mut s, "cube", "turn", 0.0))], &[[0.0, 0.0, 4.0]], 1e-4);
    same_cloud(&now, &shown(&mut reread(&mut s, None), "cube", "slide", 1.3), 1e-4);
}

/// Four wheels sharing one mesh, as a file.
fn wheels() -> String {
    let mut s = Session::new();
    bx(&mut s, "w0", [1.0; 3], [0.0; 3]);
    for k in 1..4 {
        ok(&mut s, json!({"op":"duplicate","object":"w0","name":format!("w{k}"),"linked":true,"translate":[3 * k, 0, 0]}));
    }
    ok(&mut s, json!({"op":"export_glb"}))["glb_base64"].as_str().unwrap().to_string()
}

#[test]
fn an_edit_of_one_imported_wheel_changes_that_one() {
    let faces = |s: &Session| ["w0", "w1", "w2", "w3"].map(|n| s.object(n).unwrap().world_faces());
    let read = || {
        let mut s = Session::new();
        ok(&mut s, json!({"op":"import_gltf","data":wheels()}));
        assert_eq!(s.total_faces(), 12, "stored once");
        s
    };
    let mut s = read();
    assert_eq!(node(&mut s, "w1")["on_edit"], "single_user");
    let r = ok(&mut s, json!({"op":"subdivide","object":"w1"}));
    assert_eq!(faces(&s), [12, 36, 12, 12]);
    assert!(!r["changed_objects"].to_string().contains("w0"), "{r}");
    assert_eq!(node(&mut s, "w0")["users"], 3);
    // A modifier as well.
    ok(&mut s, json!({"op":"add_modifier","object":"w2","modifier":{"type":"mirror","axis":"x"}}));
    assert_eq!(faces(&s), [12, 36, 12, 12]);
    assert_eq!(node(&mut s, "w0")["users"], 2);
    // A copy the user links to one of them follows it; the file's do not.
    for on_edit in [Value::Null, json!("all")] {
        let mut s = read();
        let mut cmd = json!({"op":"duplicate","object":"w1","name":"spare","linked":true,"translate":[0,5,0]});
        if !on_edit.is_null() {
            cmd["on_edit"] = on_edit;
        }
        ok(&mut s, cmd);
        ok(&mut s, json!({"op":"subdivide","object":"w1"}));
        assert_eq!(faces(&s), [12, 36, 12, 12]);
        assert_eq!(s.object("spare").unwrap().world_faces(), 36);
        ok(&mut s, json!({"op":"undo"}));
        ok(&mut s, json!({"op":"undo"}));
        assert_eq!(node(&mut s, "w1")["users"], 4);
        // And so do scattered copies.
        ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"floor","size":[20,1,20]}));
        ok(&mut s, json!({"op":"scatter","objects":"w1","on":"floor","name":"many","count":5,"seed":1}));
        ok(&mut s, json!({"op":"subdivide","object":"w1"}));
        assert_eq!(faces(&s), [12, 36, 12, 12]);
        assert_eq!(s.object("many").unwrap().world_faces(), 180);
    }
}

#[test]
fn flattened_instances_do_not_count_in_the_budget() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"set_limits","max_total_faces":5000}));
    ok(&mut s, json!({"op":"import_gltf","data":instanced(10_000, 1, true),"keep_nodes":false}));
}

#[cfg(feature = "weights")]
#[test]
fn a_moved_skinned_mesh_takes_its_skeleton_along() {
    use crate::scene_graph::Affine;
    let mut s = leg();
    let was = exported_pose(&mut s);
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"floor","size":[9,1,9],"center":[0,-3,0]}));
    // `transform` with a turn and a scale, then `place`, a plain move.
    ok(&mut s, json!({"op":"transform","object":"leg","target":"object","translate":[1,0,2],"rotate_deg":[0,90,0],"scale":2,"pivot":"origin"}));
    let a = super::scene_cmd::trs_affine([1.0, 0.0, 2.0], [0.0, 90.0, 0.0], [2.0; 3]);
    same_cloud(&exported_pose(&mut s), &moved(&was, &a), 1e-4);
    let y = |s: &Session| s.object("leg").unwrap().mesh.bounding_box().unwrap().min[1];
    let from = y(&s);
    ok(&mut s, json!({"op":"place","object":"leg","on":"floor"}));
    let down = Affine::translation([0.0, f64::from(y(&s) - from), 0.0]);
    assert!(down.t[1] < -2.0);
    same_cloud(&exported_pose(&mut s), &moved(&was, &down.mul(&a)), 1e-4);

    // A skeleton cannot follow a stretch or a mirror: it stays, animated or
    // not, and that is said. (0.6.0 did so, and its sessions must open.)
    let rig = s.skeleton("rig").unwrap().clone();
    for scale in [json!([1, 2, 1]), json!([-1, 1, 1])] {
        let r = ok(&mut s, json!({"op":"transform","object":"leg","target":"object","scale":scale}));
        assert!(r["warnings"].to_string().contains("stretched or mirrored"), "{r}");
        assert_eq!(*s.skeleton("rig").unwrap(), rig);
    }
}

/// A garment is fitted by moving it over the body whose skeleton it shares:
/// the skeleton stays, and a warning says so.
#[cfg(feature = "weights")]
#[test]
fn a_shared_skeleton_stays_when_one_mesh_moves() {
    let mut s = leg();
    let rig = s.skeleton("rig").unwrap().clone();
    let r = ok(&mut s, json!({"op":"duplicate","object":"leg","name":"sock","scale":1.1}));
    assert!(r["warnings"].as_array().is_none_or(Vec::is_empty), "{r}");
    for by in [json!([1, 0, 0]), json!([0, 1, 0])] {
        let r = ok(&mut s, json!({"op":"transform","object":"sock","target":"object","translate":by}));
        let w = r["warnings"].to_string();
        assert!(w.contains("'leg' uses it too") && w.contains("'rig'"), "{r}");
    }
    assert_eq!(*s.skeleton("rig").unwrap(), rig);
}

/// An object parented to an animated set takes no part in its motion's
/// import, and a set renamed by another tool is still one.
#[test]
fn a_sets_motion_comes_back_on_the_set() {
    for (how, n, rename) in [("nodes", 5, false), ("nodes", 5, true), ("nodes", 1, false), ("gpu", 5, false)] {
        let mut s = rocks(n);
        bx(&mut s, "lamp", [0.5; 3], [2.0, 1.0, 0.0]);
        ok(&mut s, json!({"op":"parent","objects":"lamp","to":"rocks"}));
        key(&mut s, "rocks", "spin", false);
        let was = shown(&mut s, "rocks", "spin", 1.0);
        let r = ok(&mut s, json!({"op":"export_glb","instancing":how}));
        let mut data = r["glb_base64"].as_str().unwrap().to_string();
        if rename {
            let glb = base64::decode(&data).unwrap();
            let end = 20 + u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
            let mut doc: Value = serde_json::from_slice(&glb[20..end]).unwrap();
            let nodes = doc["nodes"].as_array_mut().unwrap();
            nodes.iter_mut().find(|n| n["name"] == "rocks").unwrap()["name"] = json!("stones");
            data = pack(&doc, &glb[end + 8..]);
        }
        let mut t = Session::new();
        let i = ok(&mut t, json!({"op":"import_gltf","data":data}));
        assert!(!i["warnings"].to_string().contains("channel"), "{how} {n}: {i}");
        let set = if rename { "stones" } else { "rocks" };
        let items = t.object(set).unwrap().shared().map(|x| x.1.map(|x| x.len()));
        assert_eq!(items, Some(Some(n)), "{how}");
        let lamp = t.display_mesh("lamp").unwrap().positions().to_vec();
        same_cloud(&was, &shown(&mut t, set, "spin", 1.0), 1e-4);
        assert_eq!(lamp, t.display_mesh("lamp").unwrap().positions(), "{how}: the lamp has no keys");
    }
}

#[test]
fn animated_sets_meshes_count_against_the_budget() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"grid","name":"ground","nx":1,"ny":1,"size_x":10,"size_y":10}));
    ok(&mut s, json!({"op":"transform","object":"ground","target":"object","rotate_deg":[-90,0,0]}));
    ok(&mut s, json!({"op":"create_primitive","kind":"grid","name":"rock","nx":440,"ny":440}));
    ok(&mut s, json!({"op":"scatter","objects":"rock","on":"ground","name":"set","count":1,"seed":1}));
    for k in 0..300 {
        let name = format!("s{k}");
        ok(&mut s, json!({"op":"duplicate","object":"set","name":name,"linked":true}));
        ok(&mut s, json!({"op":"keyframe","action":"spin","object":name,"time":0,"transform":{"euler":[0,90,0]}}));
    }
    let e = err(&mut s, json!({"op":"export_glb"}));
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(e["estimated_faces"], 300 * 193_600, "{e}");
}

#[test]
fn a_join_under_another_sources_name_starts_without_keys() {
    let mut s = Session::new();
    bx(&mut s, "a", [1.0; 3], [0.0; 3]);
    bx(&mut s, "b", [1.0; 3], [3.0, 0.0, 0.0]);
    key(&mut s, "a", "one", false);
    key(&mut s, "b", "two", false);
    let r = ok(&mut s, json!({"op":"join","objects":["a","b"],"name":"b"}));
    let w = r["warnings"].to_string();
    assert!(w.contains("'a'") && w.contains("'b'") && w.contains("keys"), "{r}");
    assert!(s.actions.iter().all(|a| a.channels.is_empty()));
    ok(&mut s, json!({"op":"undo"}));
    assert!(s.actions.iter().all(|a| a.channels.len() == 1));
    // Under the first one's name it stands where that one's keys act.
    ok(&mut s, json!({"op":"join","objects":["a","b"],"name":"a"}));
    let left: Vec<_> = s.actions.iter().map(|a| (a.name.as_str(), a.channels.len())).collect();
    assert_eq!(left, [("one", 1), ("two", 0)]);
}

#[cfg(feature = "weights")]
#[test]
fn deleting_an_object_leaves_the_rest_of_its_action() {
    let mut s = leg();
    let kick = s.actions[0].channels.len();
    for n in ["a", "b"] {
        bx(&mut s, n, [1.0; 3], [3.0, 0.0, 0.0]);
        key(&mut s, n, "kick", false);
    }
    let (leg1, b1) = (shown(&mut s, "leg", "kick", 1.0), shown(&mut s, "b", "kick", 1.0));
    ok(&mut s, json!({"op":"delete_object","object":"a"}));
    assert_eq!(s.actions[0].channels.len(), kick + 1);
    assert_eq!(shown(&mut s, "leg", "kick", 1.0), leg1);
    assert_eq!(shown(&mut s, "b", "kick", 1.0), b1);
}

#[cfg(feature = "uv")]
#[test]
fn two_split_copies_count_once_each() {
    let mut s = Session::new();
    bx(&mut s, "c0", [1.0; 3], [0.0; 3]);
    for (n, how) in [("c1", "single_user"), ("c2", "all")] {
        ok(&mut s, json!({"op":"duplicate","object":"c0","name":n,"linked":true,"on_edit":how}));
    }
    // One mesh for c0 and c2, one of its own for c1: 12 faces.
    ok(&mut s, json!({"op":"set_limits","max_total_faces":12}));
    ok(&mut s, json!({"op":"uv_texel","objects":["c1","c2"],"mode":"set","density":300}));
    assert!(s.object("c1").unwrap().shared().is_none());
    assert_eq!(shared_ptr(&s, "c0"), shared_ptr(&s, "c2"));
    assert_eq!(s.total_faces(), 12);
}

/// A first key acts about the object's own origin and axes, wherever it was
/// put before; the file has its node there.
#[test]
fn a_placed_object_is_keyed_in_its_own_frame() {
    let at = [0.6f32, 0.3, 0.7];
    // Turning keys on top of the last two would shear a node.
    for scale in [json!(1), json!(2), json!([1, 2, 3]), json!([-1, 1, 1])] {
        let mut s = Session::new();
        ok(&mut s, json!({"op":"add_empty","name":"hub","translate":[0.5,0.3,0.7]}));
        bx(&mut s, "wheel", [0.2, 0.4, 0.6], [5.0, 0.0, 0.0]);
        ok(&mut s, json!({"op":"set_origin","object":"wheel","to":"bbox_center"}));
        // Its own Y axis is the scene's Z.
        ok(&mut s, json!({"op":"set_transform","object":"wheel","translate":at,"rotate_deg":[90,0,0],"scale":scale}));
        ok(&mut s, json!({"op":"parent","objects":"wheel","to":"hub"}));
        for (t, a) in [(0, 0), (1, 90)] {
            let r = ok(&mut s, json!({"op":"keyframe","action":"roll","object":"wheel","time":t,"transform":{"euler":[0,a,0]}}));
            assert!(!r["warnings"].to_string().contains("act about"), "{scale}: {r}");
        }
        let rest = shown(&mut s, "wheel", "roll", 0.0);
        let mut r = reread(&mut s, None);
        let o = r.object("wheel").unwrap().frame().t;
        assert!((0..3).all(|k| (o[k] - f64::from(at[k])).abs() < 1e-5), "{scale}: {o:?}");
        for t in [0.0f32, 0.3, 1.0] {
            // The same turn about the same point, made in the scene.
            let mut a = super::scene_cmd::trs_affine([0.0; 3], [0.0, 0.0, 90.0 * t], [1.0; 3]);
            let (c, x) = (at.map(f64::from), a.vector(at.map(f64::from)));
            a.t = std::array::from_fn(|k| c[k] - x[k]);
            let p = shown(&mut s, "wheel", "roll", t);
            same_cloud(&p, &moved(&rest, &a), 1e-4);
            same_cloud(&p, &shown(&mut r, "wheel", "roll", t), 1e-4);
        }
    }
    // Nothing of its own: the scene's origin, as in 0.6.0.
    let mut s = Session::new();
    bx(&mut s, "a", [1.0; 3], [0.0; 3]);
    ok(&mut s, json!({"op":"transform","object":"a","target":"object","translate":[2,0,0]}));
    ok(&mut s, json!({"op":"keyframe","action":"turn","object":"a","time":0,"transform":{"euler":[0,90,0]}}));
    same_cloud(&[mean(&shown(&mut s, "a", "turn", 0.0))], &[[0.0, 0.0, -2.0]], 1e-4);
}
