//! Command tests for the scene graph: parents, empties, collections,
//! transforms, linked duplicates, cameras and lights, and their glTF round
//! trip.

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
    let before = s.objects().to_vec();
    let out = run(s, cmd.clone());
    assert_eq!(out["ok"], false, "command {cmd} should fail: {out}");
    // A failed command changes nothing.
    assert_eq!(before.len(), s.objects().len());
    for (a, b) in before.iter().zip(s.objects()) {
        assert!(a.name == b.name && a.mesh == b.mesh && a.node == b.node, "{cmd} changed {}", a.name);
    }
    out["error"].clone()
}

fn bx(s: &mut Session, name: &str, size: [f32; 3], center: [f32; 3]) {
    ok(
        s,
        json!({"op":"create_primitive","kind":"cube","name":name,"size":size,"center":center}),
    );
}

fn node(s: &mut Session, name: &str) -> Value {
    ok(s, json!({"op":"query","object":name,"include":["transform"]}))["query"]["node"].clone()
}

fn v3(v: &Value) -> [f64; 3] {
    std::array::from_fn(|i| v[i].as_f64().unwrap())
}

fn near(a: &Value, b: [f64; 3]) {
    let a = v3(a);
    for i in 0..3 {
        assert!((a[i] - b[i]).abs() < 1e-4, "{a:?} != {b:?}");
    }
}

fn center(s: &Session, name: &str) -> [f64; 3] {
    let b = s.object(name).unwrap().world_mesh("test", u64::MAX).unwrap().bounding_box().unwrap();
    b.center().map(f64::from)
}

fn near3(a: [f64; 3], b: [f64; 3]) {
    for i in 0..3 {
        assert!((a[i] - b[i]).abs() < 1e-4, "{a:?} != {b:?}");
    }
}

fn glb(s: &mut Session, extra: Value) -> (String, Value) {
    let mut c = json!({"op":"export_glb"});
    for (k, v) in extra.as_object().unwrap() {
        c[k] = v.clone();
    }
    let b64 = ok(s, c)["glb_base64"].as_str().unwrap().to_string();
    let b = base64::decode(&b64).unwrap();
    let n = u32::from_le_bytes(b[12..16].try_into().unwrap()) as usize;
    (b64, serde_json::from_slice(&b[20..20 + n]).unwrap())
}

/// Sorted world positions of every object with a mesh.
fn cloud(s: &Session) -> Vec<[i64; 3]> {
    let mut out: Vec<[i64; 3]> = s
        .objects()
        .iter()
        .flat_map(|o| {
            let m = o.world_mesh("test", u64::MAX).unwrap();
            m.vertices().map(|v| m.position(v).map(|x| (x as f64 * 1e3).round() as i64)).collect::<Vec<_>>()
        })
        .collect();
    out.sort_unstable();
    out
}

#[test]
fn children_follow_and_unparent() {
    let mut s = Session::new();
    bx(&mut s, "a", [1.0; 3], [0.0; 3]);
    bx(&mut s, "b", [1.0; 3], [2.0, 0.0, 0.0]);
    bx(&mut s, "c", [1.0; 3], [4.0, 0.0, 0.0]);
    ok(&mut s, json!({"op":"parent","objects":"b","to":"a"}));
    ok(&mut s, json!({"op":"parent","objects":["c"],"to":"b"}));
    near3(center(&s, "c"), [4.0, 0.0, 0.0]);
    let r = ok(&mut s, json!({"op":"transform","object":"a","translate":[0,1,0]}));
    let ch: Vec<&str> = r["changed_objects"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(ch.contains(&"b") && ch.contains(&"c"), "{ch:?}");
    near3(center(&s, "c"), [4.0, 1.0, 0.0]);
    near(&node(&mut s, "c")["world"]["translate"], [0.0, 1.0, 0.0]);
    near(&node(&mut s, "c")["local"]["translate"], [0.0; 3]);
    ok(&mut s, json!({"op":"undo"}));
    near3(center(&s, "c"), [4.0, 0.0, 0.0]);
    ok(&mut s, json!({"op":"redo"}));
    near3(center(&s, "c"), [4.0, 1.0, 0.0]);
    // A turn about the world origin carries the grandchild round.
    ok(&mut s, json!({"op":"set_transform","object":"a","rotate_deg":[0,90,0],"translate":[0,0,0]}));
    near3(center(&s, "c"), [0.0, 0.0, -4.0]);
    near(&node(&mut s, "c")["world"]["rotate_deg"], [0.0, 90.0, 0.0]);
    ok(&mut s, json!({"op":"unparent","objects":"b"}));
    near3(center(&s, "b"), [0.0, 0.0, -2.0]);
    // Without keep_world the local transform (none) becomes the scene one.
    ok(&mut s, json!({"op":"parent","objects":"b","to":"a"}));
    ok(&mut s, json!({"op":"unparent","objects":"b","keep_world":false}));
    near3(center(&s, "b"), [2.0, 0.0, 0.0]);
    near3(center(&s, "c"), [4.0, 0.0, 0.0]);
}

#[test]
fn edits_of_some_vertices_leave_children() {
    let mut s = Session::new();
    bx(&mut s, "a", [1.0; 3], [0.0; 3]);
    bx(&mut s, "b", [1.0; 3], [2.0, 0.0, 0.0]);
    ok(&mut s, json!({"op":"parent","objects":"b","to":"a"}));
    ok(&mut s, json!({"op":"transform","object":"a","faces":[0],"translate":[0,1,0]}));
    near3(center(&s, "b"), [2.0, 0.0, 0.0]);
    ok(&mut s, json!({"op":"place","object":"a","on":"b","at":[2,0]}));
    // b is a child of a: a moved onto it, so b moved as well.
    assert!(center(&s, "b")[1] > 0.5 || center(&s, "b")[0] != 2.0, "{:?}", center(&s, "b"));
}

#[test]
fn cycles_and_bad_input_are_refused() {
    let mut s = Session::new();
    for n in ["a", "b", "c"] {
        bx(&mut s, n, [1.0; 3], [0.0; 3]);
    }
    ok(&mut s, json!({"op":"parent","objects":"b","to":"a"}));
    ok(&mut s, json!({"op":"parent","objects":"c","to":"b"}));
    let e = err(&mut s, json!({"op":"parent","objects":"a","to":"c"}));
    assert!(e["message"].as_str().unwrap().contains("cycle"), "{e}");
    let e = err(&mut s, json!({"op":"parent","objects":"a","to":"a"}));
    assert!(e["message"].as_str().unwrap().contains("own parent"), "{e}");
    err(&mut s, json!({"op":"parent","objects":"x","to":"a"}));
    err(&mut s, json!({"op":"parent","objects":"a","to":"x"}));
    err(&mut s, json!({"op":"parent","objects":[],"to":"a"}));
    err(&mut s, json!({"op":"set_transform","object":"a","scale":0}));
    err(&mut s, json!({"op":"set_transform","object":"a"}));
    err(&mut s, json!({"op":"set_transform","object":"a","rotate_deg":[0,0,0],"quaternion":[0,0,0,1]}));
    err(&mut s, json!({"op":"set_transform","object":"a","quaternion":[0,0,0,0]}));
    err(&mut s, json!({"op":"add_empty","name":"a"}));
    err(&mut s, json!({"op":"add_empty","parent":"nope"}));
    err(&mut s, json!({"op":"collection","name":" ","objects":"a"}));
    // A deleted parent frees its children, and undo puts them back.
    let r = ok(&mut s, json!({"op":"delete_object","object":"a"}));
    assert!(r["warnings"].to_string().contains("parent"), "{r}");
    assert!(node(&mut s, "b")["parent"].is_null());
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(node(&mut s, "b")["parent"], "a");
    ok(&mut s, json!({"op":"rename_object","object":"a","name":"root"}));
    assert_eq!(node(&mut s, "b")["parent"], "root");
    assert_eq!(node(&mut s, "root")["children"], json!(["b"]));
}

#[test]
fn empties_and_set_origin() {
    let mut s = Session::new();
    bx(&mut s, "box", [1.0; 3], [3.0, 0.5, 0.0]);
    ok(&mut s, json!({"op":"add_empty","name":"pivot","translate":[3,0,0]}));
    ok(&mut s, json!({"op":"parent","objects":"box","to":"pivot"}));
    ok(&mut s, json!({"op":"set_transform","object":"pivot","rotate_deg":[0,0,90]}));
    near3(center(&s, "box"), [2.5, 0.0, 0.0]);
    ok(&mut s, json!({"op":"set_transform","object":"pivot","rotate_deg":[0,0,0],"scale":2}));
    near3(center(&s, "box"), [3.0, 1.0, 0.0]);
    // Origin at the bottom: geometry stays, then the turn is about it.
    ok(&mut s, json!({"op":"unparent","objects":"box"}));
    ok(&mut s, json!({"op":"set_origin","object":"box","to":"bottom","reset_axes":true}));
    near3(center(&s, "box"), [3.0, 1.0, 0.0]);
    near(&node(&mut s, "box")["world"]["translate"], [3.0, 0.0, 0.0]);
    near(&node(&mut s, "box")["world"]["scale"], [1.0; 3]);
    ok(&mut s, json!({"op":"set_transform","object":"box","rotate_deg":[180,0,0]}));
    near3(center(&s, "box"), [3.0, -1.0, 0.0]);
    // Mesh ops refuse an empty, by name.
    let e = err(&mut s, json!({"op":"subdivide","object":"pivot"}));
    assert!(e["message"].as_str().unwrap().contains("empty"), "{e}");
    err(&mut s, json!({"op":"set_origin","object":"pivot","to":[0,0,0]}));
    // Nested empties compose.
    ok(&mut s, json!({"op":"add_empty","name":"tip","translate":[1,0,0],"parent":"pivot"}));
    near(&node(&mut s, "tip")["world"]["translate"], [5.0, 0.0, 0.0]);
    near(&node(&mut s, "tip")["local"]["translate"], [1.0, 0.0, 0.0]);
    ok(&mut s, json!({"op":"set_transform","object":"tip","translate":[0,7,0],"space":"world"}));
    near(&node(&mut s, "tip")["world"]["translate"], [0.0, 7.0, 0.0]);
}

#[test]
fn linked_edits_one_or_all() {
    let mut s = Session::new();
    bx(&mut s, "a", [1.0; 3], [0.0; 3]);
    ok(&mut s, json!({"op":"duplicate","object":"a","name":"b","linked":true,"translate":[3,0,0]}));
    assert_eq!(s.total_faces(), 6, "stored once");
    assert_eq!(node(&mut s, "b")["users"], 2);
    near3(center(&s, "b"), [3.0, 0.0, 0.0]);
    let before = cloud(&s);
    let r = ok(&mut s, json!({"op":"subdivide","object":"b"}));
    assert!(r["changed_objects"].to_string().contains("\"a\""), "{r}");
    assert_eq!(s.object("a").unwrap().world_mesh("test", u64::MAX).unwrap().num_faces(), 24);
    assert_eq!(s.object("b").unwrap().world_mesh("test", u64::MAX).unwrap().num_faces(), 24);
    near3(center(&s, "a"), [0.0; 3]);
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(cloud(&s), before);
    assert_eq!(node(&mut s, "a")["users"], 2);
    // Moving one moves only it, and keeps the link.
    ok(&mut s, json!({"op":"transform","object":"b","rotate_deg":[0,45,0],"scale":[1,2,1]}));
    assert_eq!(node(&mut s, "b")["users"], 2);
    near3(center(&s, "a"), [0.0; 3]);
    // single_user: the edited one splits off.
    ok(&mut s, json!({"op":"set_linked_edit","object":"a","on_edit":"single_user"}));
    let r = ok(&mut s, json!({"op":"extrude","object":"a","faces":[0],"distance":0.5}));
    assert!(r["warnings"].to_string().contains("mesh of its own"), "{r}");
    assert_eq!(s.object("a").unwrap().mesh.num_faces(), 10);
    assert_eq!(s.object("b").unwrap().world_mesh("test", u64::MAX).unwrap().num_faces(), 6);
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(node(&mut s, "a")["users"], 2);
    ok(&mut s, json!({"op":"redo"}));
    assert_eq!(s.object("a").unwrap().mesh.num_faces(), 10);
    ok(&mut s, json!({"op":"undo"}));
    ok(&mut s, json!({"op":"make_single_user","objects":"*"}));
    assert_eq!(s.total_faces(), 12);
    let r = ok(&mut s, json!({"op":"make_single_user","objects":"a"}));
    assert!(r["warnings"].to_string().contains("nothing changed"), "{r}");
}

#[test]
fn linked_objects_in_other_commands() {
    let mut s = Session::new();
    bx(&mut s, "a", [1.0; 3], [0.0; 3]);
    ok(&mut s, json!({"op":"duplicate","object":"a","name":"b","linked":true,"translate":[0,5,0]}));
    // Reads leave the link alone; a selection stays on its object.
    ok(&mut s, json!({"op":"query","object":"b","include":["counts","faces","validate","volume"]}));
    ok(&mut s, json!({"op":"select","object":"b","select":{"faces":[0,1]}}));
    assert_eq!(node(&mut s, "b")["users"], 2);
    assert!(s.object("a").unwrap().selection.is_empty());
    // A rigid placement keeps it too.
    ok(&mut s, json!({"op":"align","object":"b","to":"a","axis":"x","mode":"min"}));
    assert_eq!(node(&mut s, "b")["users"], 2);
    // One command that would edit both sides of a link.
    err(&mut s, json!({"op":"add_modifier","object":"b","modifier":{"type":"subdivide"}}));
    // An ordinary copy, and a join, have their own mesh.
    ok(&mut s, json!({"op":"duplicate","object":"b","name":"own"}));
    assert_eq!(node(&mut s, "own")["kind"], "mesh");
    ok(&mut s, json!({"op":"join","objects":["a","b"],"name":"both"}));
    assert_eq!(s.object("both").unwrap().mesh.num_faces(), 12);
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(node(&mut s, "a")["users"], 2);
    // Sharing needs a plain mesh.
    ok(&mut s, json!({"op":"add_modifier","object":"own","modifier":{"type":"mirror","axis":"x"}}));
    let e = err(&mut s, json!({"op":"duplicate","object":"own","linked":true}));
    assert!(e["message"].as_str().unwrap().contains("modifiers"), "{e}");
    err(&mut s, json!({"op":"duplicate","object":"a","on_edit":"all"}));
    err(&mut s, json!({"op":"set_linked_edit","object":"own","on_edit":"all"}));
}

#[test]
fn collections_and_queries() {
    let mut s = Session::new();
    bx(&mut s, "a", [1.0; 3], [0.0; 3]);
    bx(&mut s, "b", [1.0; 3], [2.0, 0.0, 0.0]);
    ok(&mut s, json!({"op":"collection","name":"props","objects":"*"}));
    ok(&mut s, json!({"op":"collection","name":"big","objects":["b"]}));
    assert_eq!(node(&mut s, "b")["collections"], json!(["big", "props"]));
    ok(&mut s, json!({"op":"collection","name":"props","objects":"b","action":"remove"}));
    assert_eq!(node(&mut s, "b")["collections"], json!(["big"]));
    let r = ok(&mut s, json!({"op":"collection","name":"props","objects":"b","action":"remove"}));
    assert!(r["warnings"].to_string().contains("nothing changed"), "{r}");
    let q = ok(&mut s, json!({"op":"query","include":["objects"]}));
    assert_eq!(q["query"]["objects"][0]["collections"], json!(["props"]));
    ok(&mut s, json!({"op":"undo"}));
    ok(&mut s, json!({"op":"undo"}));
    let n = node(&mut s, "b");
    assert_eq!(n["collections"], json!(["props"]));
}

#[test]
fn cameras_and_lights() {
    let mut s = Session::new();
    let r = ok(
        &mut s,
        json!({"op":"set_camera","name":"cam","translate":[0,0,5],"look_at":[0,0,0],"fov_deg":40,"aspect":1.5}),
    );
    near(&r["node"]["world"]["rotate_deg"], [0.0; 3]);
    ok(&mut s, json!({"op":"set_camera","name":"cam","fov_deg":30}));
    let n = node(&mut s, "cam");
    assert_eq!(n["device"]["aspect"], 1.5);
    assert!((n["device"]["fov_deg"].as_f64().unwrap() - 30.0).abs() < 1e-3);
    ok(&mut s, json!({"op":"set_light","name":"sun","kind":"sun","translate":[0,5,0],"look_at":[0,0,0],"color":[1,0.5,0.25]}));
    ok(&mut s, json!({"op":"set_light","name":"spot","kind":"spot","angle_deg":60,"blend":0.5,"range":9}));
    err(&mut s, json!({"op":"set_light","name":"cam"}));
    err(&mut s, json!({"op":"set_camera","name":"c2","fov_deg":180}));
    err(&mut s, json!({"op":"set_camera","name":"c2","near":5,"far":2}));
    err(&mut s, json!({"op":"set_camera","name":"c2","look_at":[0,0,0]}));
    err(&mut s, json!({"op":"set_light","name":"l2","color":[2,0,0]}));
    err(&mut s, json!({"op":"set_light","name":"l2","intensity":-1}));
    // Sunlight falls from above.
    let f = s.object("sun").unwrap().frame();
    near3(f.vector([0.0, 0.0, -1.0]), [0.0, -1.0, 0.0]);
    let (b64, doc) = glb(&mut s, json!({}));
    assert_eq!(doc["cameras"].as_array().unwrap().len(), 1);
    assert_eq!(doc["extensions"]["KHR_lights_punctual"]["lights"].as_array().unwrap().len(), 2);
    assert_eq!(doc["extensionsUsed"], json!(["KHR_lights_punctual"]));
    let mut t = Session::new();
    ok(&mut t, json!({"op":"import_gltf","data":b64}));
    for n in ["cam", "sun", "spot"] {
        assert_eq!(node(&mut s, n)["device"], node(&mut t, n)["device"], "{n}");
        assert_eq!(node(&mut s, n)["world"], node(&mut t, n)["world"], "{n}");
    }
}

#[test]
fn gltf_keeps_the_tree() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"add_empty","name":"cart","translate":[1,2,3],"rotate_deg":[10,20,30]}));
    bx(&mut s, "body", [2.0, 1.0, 1.0], [1.0, 2.5, 3.0]);
    bx(&mut s, "w1", [0.5; 3], [0.0, 2.0, 3.0]);
    ok(&mut s, json!({"op":"set_origin","object":"w1","to":"bbox_center"}));
    ok(&mut s, json!({"op":"duplicate","object":"w1","name":"w2","linked":true,"translate":[2,0,0],"scale":[1,2,1]}));
    ok(&mut s, json!({"op":"parent","objects":["body","w1"],"to":"cart"}));
    ok(&mut s, json!({"op":"parent","objects":"w2","to":"body"}));
    ok(&mut s, json!({"op":"collection","name":"wheels","objects":["w1","w2"]}));
    let (b64, doc) = glb(&mut s, json!({}));
    assert_eq!(doc["meshes"].as_array().unwrap().len(), 2, "the linked mesh is written once");
    assert_eq!(doc["scenes"][0]["nodes"].as_array().unwrap().len(), 1);
    let mut t = Session::new();
    ok(&mut t, json!({"op":"import_gltf","data":b64.clone()}));
    assert_eq!(cloud(&t), cloud(&s));
    for n in ["cart", "body", "w1", "w2"] {
        let (a, b) = (node(&mut s, n), node(&mut t, n));
        for k in ["parent", "kind", "users", "collections"] {
            assert_eq!(a[k], b[k], "{n} {k}");
        }
        near(&a["local"]["translate"], v3(&b["local"]["translate"]));
        near(&a["world"]["rotate_deg"], v3(&b["world"]["rotate_deg"]));
    }
    // Twice through the file changes nothing more.
    let (again, _) = glb(&mut t, json!({}));
    let mut u = Session::new();
    ok(&mut u, json!({"op":"import_gltf","data":again}));
    assert_eq!(cloud(&u), cloud(&s));
    // Flattened: plain meshes in place.
    let mut f = Session::new();
    ok(&mut f, json!({"op":"import_gltf","data":b64,"keep_nodes":false}));
    assert_eq!(cloud(&f), cloud(&s));
    assert!(f.objects().iter().all(|o| o.node().is_none()));
    // A parent left out of the export: children keep their place.
    let (b64, _) = glb(&mut s, json!({"objects":["w1","w2"]}));
    let mut p = Session::new();
    ok(&mut p, json!({"op":"import_gltf","data":b64}));
    near3(center(&p, "w2"), center(&s, "w2"));
    // One import is one undo step.
    ok(&mut p, json!({"op":"undo"}));
    assert!(p.objects().is_empty());
}

#[test]
fn sheared_children_export_in_place() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"add_empty","name":"e"}));
    bx(&mut s, "a", [1.0; 3], [0.5, 0.0, 0.0]);
    ok(&mut s, json!({"op":"duplicate","object":"a","name":"l","linked":true,"translate":[3,0,0]}));
    ok(&mut s, json!({"op":"set_transform","object":"a","rotate_deg":[0,0,45]}));
    ok(&mut s, json!({"op":"parent","objects":["a","l"],"to":"e"}));
    ok(&mut s, json!({"op":"set_transform","object":"l","rotate_deg":[0,30,0]}));
    ok(&mut s, json!({"op":"set_transform","object":"e","scale":[3,1,1]}));
    assert_eq!(node(&mut s, "a")["world"]["sheared"], true);
    ok(&mut s, json!({"op":"unparent","objects":["a","l"]}));
    let (b64, _) = glb(&mut s, json!({}));
    let mut t = Session::new();
    ok(&mut t, json!({"op":"import_gltf","data":b64}));
    assert_eq!(cloud(&t), cloud(&s));
}

/// Without scene ops the file is what it always was: no tree marks.
#[test]
fn plain_sessions_export_flat() {
    let mut s = Session::new();
    bx(&mut s, "a", [1.0; 3], [1.0, 2.0, 3.0]);
    bx(&mut s, "b", [1.0; 3], [0.0; 3]);
    let (b64, doc) = glb(&mut s, json!({}));
    assert!(doc["scenes"][0]["extras"].is_null() && doc["extensionsUsed"].is_null());
    assert!(doc["nodes"].as_array().unwrap().iter().all(|n| n["translation"].is_null()));
    for keep in [true, false] {
        let mut t = Session::new();
        ok(&mut t, json!({"op":"import_gltf","data":b64,"keep_nodes":keep}));
        assert!(t.objects().iter().all(|o| o.node().is_none()));
        assert_eq!(cloud(&t), cloud(&s));
    }
}

/// Node trees from other tools: nested transforms, a scale to nothing,
/// a cycle, indices out of range.
#[test]
fn foreign_and_hostile_trees() {
    let mut s = Session::new();
    bx(&mut s, "a", [1.0; 3], [0.0; 3]);
    let (b64, doc) = glb(&mut s, json!({}));
    let raw = base64::decode(&b64).unwrap();
    let n = u32::from_le_bytes(raw[12..16].try_into().unwrap()) as usize;
    let bin = &raw[20 + n..];
    let pack = |d: &Value| {
        let mut j = d.to_string().into_bytes();
        while j.len() % 4 != 0 {
            j.push(b' ');
        }
        let mut o = b"glTF\x02\0\0\0".to_vec();
        o.extend(((20 + j.len() + bin.len()) as u32).to_le_bytes());
        o.extend((j.len() as u32).to_le_bytes());
        o.extend(b"JSON");
        o.extend(&j);
        o.extend(bin);
        base64::encode(&o)
    };
    let mut d = doc.clone();
    d["nodes"] = json!([
        {"name":"root","translation":[1,0,0],"children":[1,2,3,4]},
        {"name":"m1","mesh":0,"translation":[0,1,0]},
        {"name":"m2","mesh":0,"translation":[0,2,0]},
        {"name":"flat","mesh":0,"scale":[0,1,1]},
        {"name":"flat2","scale":[1,0,1]}
    ]);
    d["scenes"][0]["nodes"] = json!([0]);
    let mut t = Session::new();
    let r = ok(&mut t, json!({"op":"import_gltf","data":pack(&d)}));
    near3(center(&t, "m2"), [1.0, 2.0, 0.0]);
    assert_eq!(node(&mut t, "m1")["parent"], "root");
    assert!(r["warnings"].to_string().contains("flat"), "{r}");
    // Never a panic; an error or a repaired tree.
    let nodes = [
        json!([{"children":[1],"mesh":0},{"children":[0],"mesh":0}]),
        json!([{"children":[0],"mesh":0}]),
        json!([{"children":[7],"mesh":0},{"mesh":99}]),
        json!([{"children":[1,2]},{"mesh":0,"children":[2]},{"mesh":0}]),
        json!([{"camera":5},{"mesh":0}]),
        json!([{"mesh":0,"extensions":{"KHR_lights_punctual":{"light":4}}}]),
        json!([{"mesh":0,"extensions":{"EXT_mesh_gpu_instancing":{"attributes":{"TRANSLATION":77}}}}]),
        json!([{"mesh":0,"extensions":{"EXT_mesh_gpu_instancing":{"attributes":{"TRANSLATION":0,"SCALE":1}}}}]),
        json!([{"mesh":0,"translation":[1e30,0,0],"children":[1]},{"mesh":0,"translation":[1e39,0,0]}]),
    ];
    for v in nodes {
        let mut d = doc.clone();
        d["nodes"] = v;
        d["scenes"][0]["nodes"] = json!([0]);
        let data = pack(&d);
        let _ = run(&mut Session::new(), json!({"op":"import_gltf","data":data}));
    }
    // A count no buffer backs is refused before anything is allocated.
    let mut d = doc.clone();
    for a in d["accessors"].as_array_mut().unwrap() {
        a["count"] = json!(4_000_000_000u64);
    }
    d["nodes"][0]["extensions"] = json!({"EXT_mesh_gpu_instancing":{"attributes":{"TRANSLATION":0}}});
    let out = run(&mut Session::new(), json!({"op":"import_gltf","data":pack(&d)}));
    assert_eq!(out["ok"], false);
}

#[test]
fn checkpoints_hold_the_scene() {
    let mut s = Session::new();
    bx(&mut s, "a", [1.0; 3], [0.0; 3]);
    ok(&mut s, json!({"op":"duplicate","object":"a","name":"b","linked":true,"translate":[3,0,0]}));
    ok(&mut s, json!({"op":"checkpoint","name":"c"}));
    ok(&mut s, json!({"op":"make_single_user","objects":"*"}));
    ok(&mut s, json!({"op":"parent","objects":"b","to":"a"}));
    ok(&mut s, json!({"op":"restore","name":"c"}));
    let n = node(&mut s, "b");
    assert!(n["parent"].is_null());
    assert_eq!(n["users"], 2);
}

/// A flat 4 x 4 grid under an empty that turns it about Z (its X runs along
/// the scene's Y) and doubles it, so its cells are 2 wide; `kid` is a child
/// of the grid.
fn turned_grid() -> Session {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"grid","name":"g","nx":4,"ny":4,"size_x":4,"size_y":4}));
    bx(&mut s, "kid", [1.0; 3], [0.0, 3.0, 0.0]);
    ok(&mut s, json!({"op":"add_empty","name":"p"}));
    ok(&mut s, json!({"op":"parent","objects":"g","to":"p"}));
    ok(&mut s, json!({"op":"parent","objects":"kid","to":"g"}));
    ok(&mut s, json!({"op":"set_transform","object":"p","translate":[5,1,-2],"rotate_deg":[0,0,90],"scale":[2,2,2]}));
    s
}

fn spot(s: &Session, name: &str, v: u32) -> [f64; 3] {
    let m = s.object(name).unwrap().world_mesh("test", u64::MAX).unwrap();
    m.position(crate::VertId::new(v)).map(f64::from)
}

fn plus(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| a[i] + b[i])
}

#[test]
fn proportional_moves_and_slides_of_a_child_use_scene_space() {
    let mut s = turned_grid();
    let was = s.objects().to_vec();
    let old: Vec<[f64; 3]> = (0..25).map(|v| spot(&s, "g", v)).collect();
    let (frames, kid) = ([node(&mut s, "g"), node(&mut s, "kid")], center(&s, "kid"));
    // One cell along the grid's X is 2 along the scene's Y.
    near3(old[13], plus(old[12], [0.0, 2.0, 0.0]));
    // Moves only `moved`, by that much; frames and children stay; undo.
    // (`count` vertices are reported, all but those `moved` by nothing move.)
    let mut check = |cmd: Value, count: usize, moved: &[(u32, [f64; 3])]| {
        let r = ok(&mut s, cmd.clone());
        assert_eq!(r["moved_vertices"], count, "{cmd}: {r}");
        for &(v, d) in moved {
            near3(spot(&s, "g", v), plus(old[v as usize], d));
        }
        let still = (0..25).filter(|&v| spot(&s, "g", v) == old[v as usize]).count();
        let fixed = moved.iter().filter(|x| x.1 == [0.0; 3]).count();
        assert_eq!(still, 25 - count + fixed, "{cmd}");
        assert_eq!([node(&mut s, "g"), node(&mut s, "kid")], frames, "{cmd}");
        assert_eq!(center(&s, "kid"), kid, "{cmd}");
        ok(&mut s, json!({"op":"undo"}));
        for (a, b) in was.iter().zip(s.objects()) {
            assert!(a.mesh == b.mesh && a.node == b.node, "{cmd}: undo of {}", a.name);
        }
    };
    // Neighbours are 2 away, a third of the radius from its end: smooth
    // gives them 7/27. (In the grid's own units they would be 1 away.)
    let w = 7.0 / 27.0;
    for connected in [false, true] {
        check(
            json!({"op":"transform","object":"g","vertices":[12],"translate":[0,1,3],
                "proportional":{"radius":3,"connected":connected}}),
            9,
            &[(12, [0.0, 1.0, 3.0]), (13, [0.0, w, 3.0 * w]), (17, [0.0, w, 3.0 * w])],
        );
    }
    // A turn about the scene's Z, round a pivot in the scene: vertex 13 is
    // 2 along Y from it and turns by its share of 90 degrees.
    let a = w * std::f64::consts::FRAC_PI_2;
    let turned = [-2.0 * libm::sin(a), 2.0 * libm::cos(a) - 2.0, 0.0];
    // (Vertex 12 is the pivot and does not move.)
    check(
        json!({"op":"transform","object":"g","vertices":[12],"rotate_deg":[0,0,90],"pivot":old[12],
            "proportional":{"radius":3}}),
        9,
        &[(12, [0.0; 3]), (13, turned)],
    );
    // Slides: `toward` is the scene's Y.
    let up = [0.0, 1.0, 0.0];
    check(
        json!({"op":"edge_slide","object":"g","edges":[[2,7],[7,12],[12,17],[17,22]],"factor":0.5,"toward":up}),
        5,
        &[(2, up), (12, up), (22, up)],
    );
    check(
        json!({"op":"vertex_slide","object":"g","vertices":[12],"factor":0.25,"toward":up}),
        1,
        &[(12, [0.0, 0.5, 0.0])],
    );
}

#[test]
fn a_proportional_move_of_a_whole_object_takes_its_children() {
    let by = |object: &str, radius: f32| {
        json!({"op":"transform","object":object,"target":"object","translate":[1,0,2],"proportional":{"radius":radius}})
    };
    let mut s = turned_grid();
    ok(&mut s, json!({"op":"duplicate","object":"kid","name":"twin","linked":true,"translate":[0,0,9]}));
    // A mesh, a linked copy and an empty: all as without proportional.
    for object in ["g", "twin", "p"] {
        let was = s.objects().to_vec();
        let mut plain = by(object, 1.0);
        plain.as_object_mut().unwrap().remove("proportional");
        ok(&mut s, plain);
        let want = (cloud(&s), node(&mut s, object), node(&mut s, "kid"));
        ok(&mut s, json!({"op":"undo"}));
        let r = ok(&mut s, by(object, 1.0));
        assert!(r["warnings"].to_string().contains("proportional had no vertices"), "{r}");
        assert_eq!((cloud(&s), node(&mut s, object), node(&mut s, "kid")), want, "{object}");
        ok(&mut s, json!({"op":"undo"}));
        for (a, b) in was.iter().zip(s.objects()) {
            assert!(a.mesh == b.mesh && a.node == b.node, "undo of {}", a.name);
        }
        assert_eq!(err(&mut s, by(object, 0.0))["field"], "proportional.radius");
    }
}

#[test]
fn edit_tools_follow_the_rule_for_linked_copies() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"grid","name":"g","nx":4,"ny":4,"size_x":4,"size_y":4}));
    ok(
        &mut s,
        json!({"op":"duplicate","object":"g","name":"h","linked":true,"translate":[9,0,0],"rotate_deg":[0,0,90],"scale":[2,2,2]}),
    );
    let first = s.object("g").unwrap().stored_mesh().clone();
    let cmds = [
        json!({"op":"transform","object":"h","vertices":[12],"translate":[0,1,3],"proportional":{"radius":3}}),
        json!({"op":"edge_slide","object":"h","edges":[[2,7],[7,12],[12,17],[17,22]],"factor":0.5}),
        json!({"op":"vertex_slide","object":"h","edges":[[12,13]],"factor":0.25}),
        json!({"op":"bridge","object":"h","chains":[[0,20],[4,24]],"cuts":1}),
        json!({"op":"dissolve","object":"h","vertices":[2,12]}),
        json!({"op":"limited_dissolve","object":"h"}),
    ];
    let world = |s: &Session, name: &str| s.object(name).unwrap().world_mesh("test", u64::MAX).unwrap().into_owned();
    for cmd in cmds {
        // A link the user made: both copies change, and stay linked.
        let was = s.objects().to_vec();
        ok(&mut s, cmd.clone());
        assert_eq!(node(&mut s, "h")["users"], 2, "{cmd}");
        assert_ne!(s.object("g").unwrap().stored_mesh(), &first, "{cmd}");
        assert_eq!(world(&s, "g").num_faces(), world(&s, "h").num_faces(), "{cmd}");
        let all = world(&s, "h");
        ok(&mut s, json!({"op":"undo"}));
        for (a, b) in was.iter().zip(s.objects()) {
            assert!(a.mesh == b.mesh && a.node == b.node, "{cmd}: undo of {}", a.name);
        }
        // `single_user`, as imported links are: only this copy changes, in
        // the same way, and it gets a mesh of its own.
        ok(&mut s, json!({"op":"set_linked_edit","object":"h","on_edit":"single_user"}));
        let r = ok(&mut s, cmd.clone());
        assert!(r["warnings"].to_string().contains("mesh of its own"), "{cmd}: {r}");
        assert_eq!(s.object("g").unwrap().stored_mesh(), &first, "{cmd}");
        let own = world(&s, "h");
        assert_eq!((own.num_faces(), own.num_vertices()), (all.num_faces(), all.num_vertices()), "{cmd}");
        for v in own.vertices() {
            near3(own.position(v).map(f64::from), all.position(v).map(f64::from));
        }
        ok(&mut s, json!({"op":"undo"}));
        ok(&mut s, json!({"op":"set_linked_edit","object":"h","on_edit":"all"}));
    }
}
