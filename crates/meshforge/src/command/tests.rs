//! Command API tests.

use super::*;
use crate::Scene;
use serde_json::Value;

fn ok(s: &mut Session, cmd: Value) -> Value {
    let out: Value = serde_json::from_str(&s.apply_json(&cmd.to_string())).unwrap();
    assert_eq!(out["ok"], true, "command {cmd} failed: {out}");
    out["result"].clone()
}

fn err(s: &mut Session, cmd: Value) -> Value {
    let out: Value = serde_json::from_str(&s.apply_json(&cmd.to_string())).unwrap();
    assert_eq!(out["ok"], false, "command {cmd} should fail: {out}");
    out["error"].clone()
}

fn mesh<'a>(s: &'a Session, name: &str) -> &'a Mesh {
    &s.object(name).unwrap().mesh
}

fn cube(s: &mut Session, name: &str) {
    ok(
        s,
        json!({"op":"create_primitive","kind":"cube","name":name}),
    );
}

fn ids(v: &Value) -> Vec<u32> {
    v.as_array()
        .map(|a| a.iter().map(|x| x.as_u64().unwrap() as u32).collect())
        .unwrap_or_default()
}

#[test]
fn create_primitives() {
    let mut s = Session::new();
    let r = ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","size":2}),
    );
    assert_eq!(r["object"], "cube");
    assert_eq!(r["counts"], json!({"vertices":8,"edges":12,"faces":6}));
    assert_eq!(r["history"], json!({"undo":1,"redo":0}));
    let r = ok(&mut s, json!({"op":"create_primitive","kind":"cube"}));
    assert_eq!(r["object"], "cube.1");
    let r = ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","nx":4,"ny":3,"size_x":2,"size_y":1}),
    );
    assert_eq!(r["counts"]["faces"], 12);
    let r = ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","radius":1,"segments":8,"rings":4}),
    );
    assert_eq!(r["counts"]["faces"], 32);
    let r = ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","segments":6,"capped":false,"center":[1,2,3]}),
    );
    assert_eq!(r["counts"]["faces"], 6);
    let b = mesh(&s, "cylinder").bounding_box().unwrap();
    assert!((b.center()[1] - 2.0).abs() < 1e-5);
    for o in s.objects() {
        o.mesh.validate().unwrap();
    }
    let b = mesh(&s, "cube").bounding_box().unwrap();
    assert_eq!(b.size(), [2.0; 3]);
}

#[test]
fn create_primitive_errors() {
    let mut s = Session::new();
    let e = err(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","radius":1}),
    );
    assert_eq!(e["code"], "invalid_argument");
    assert_eq!(e["field"], "radius");
    assert!(e["message"].as_str().unwrap().contains("it takes size"));
    let e = err(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","size":-1}),
    );
    assert_eq!(e["field"], "size");
    let e = err(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","segments":2}),
    );
    assert_eq!(e["field"], "segments");
    cube(&mut s, "a");
    let e = err(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"a"}),
    );
    assert_eq!(e["code"], "object_exists");
    assert_eq!(s.objects().len(), 1);
}

#[test]
fn parse_errors_are_actionable() {
    let mut s = Session::new();
    let e = err(&mut s, json!({"op":"extrud","object":"a","distance":1}));
    assert_eq!(e["code"], "parse");
    assert!(e["message"].as_str().unwrap().contains("extrude"), "{e}");
    let e = err(&mut s, json!({"op":"extrude","object":"a","distnace":1}));
    assert!(e["message"].as_str().unwrap().contains("distnace"), "{e}");
    let e = err(
        &mut s,
        json!({"op":"select","object":"a","select":{"faces":[1],"all":true}}),
    );
    assert!(
        e["message"].as_str().unwrap().contains("exactly one"),
        "{e}"
    );
    let out: Value = serde_json::from_str(&s.apply_json("{not json")).unwrap();
    assert_eq!(out["error"]["code"], "parse");
    let e = err(&mut s, json!({"op":"query","object":"nope"}));
    assert_eq!(e["code"], "unknown_object");
    assert!(e["message"].as_str().unwrap().contains("no objects"));
}

#[test]
fn select_by_direction_box_ids() {
    let mut s = Session::new();
    cube(&mut s, "a");
    let r = ok(
        &mut s,
        json!({"op":"select","object":"a","select":{"faces_facing":[0,1,0],"within_deg":10}}),
    );
    assert_eq!(
        r["selection"],
        json!({"domain":"faces","count":1,"ids":[3]})
    );
    // Cube face order documented in docs/command-api.md.
    let m = mesh(&s, "a");
    let expect = [
        [0.0, 0.0, -1.0],
        [0.0, 0.0, 1.0],
        [0.0, -1.0, 0.0],
        [0.0, 1.0, 0.0],
        [-1.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
    ];
    for (f, n) in expect.iter().enumerate() {
        assert_eq!(m.face_normal(FaceId::new(f as u32)), *n);
    }
    let r = ok(
        &mut s,
        json!({"op":"select","object":"a","select":{"faces_facing":[0,1,0],"within_deg":91}}),
    );
    assert_eq!(r["selection"]["count"], 5);
    let r = ok(
        &mut s,
        json!({"op":"select","object":"a","select":{"in_box":{"min":[-1,0.4,-1],"max":[1,1,1]},"domain":"vertices"}}),
    );
    assert_eq!(r["selection"]["domain"], "vertices");
    assert_eq!(r["selection"]["count"], 4);
    let r = ok(
        &mut s,
        json!({"op":"select","object":"a","select":{"in_box":{"min":[-1,0.4,-1],"max":[1,1,1]}}}),
    );
    assert_eq!(ids(&r["selection"]["ids"]), vec![3]);
    let r = ok(
        &mut s,
        json!({"op":"select","object":"a","select":{"faces":[5,1,1]}}),
    );
    assert_eq!(ids(&r["selection"]["ids"]), vec![1, 5]);
    let r = ok(
        &mut s,
        json!({"op":"select","object":"a","select":{"faces":[0]},"mode":"add"}),
    );
    assert_eq!(ids(&r["selection"]["ids"]), vec![0, 1, 5]);
    let r = ok(
        &mut s,
        json!({"op":"select","object":"a","select":{"faces":[1]},"mode":"subtract"}),
    );
    assert_eq!(ids(&r["selection"]["ids"]), vec![0, 5]);
    let r = ok(
        &mut s,
        json!({"op":"select","object":"a","select":{"faces":[5,4]},"mode":"intersect"}),
    );
    assert_eq!(ids(&r["selection"]["ids"]), vec![5]);
    let r = ok(
        &mut s,
        json!({"op":"select","object":"a","select":{"invert":true}}),
    );
    assert_eq!(ids(&r["selection"]["ids"]), vec![0, 1, 2, 3, 4]);
    let r = ok(
        &mut s,
        json!({"op":"select","object":"a","select":{"all":true,"domain":"vertices"}}),
    );
    assert_eq!(r["selection"]["count"], 8);
    let r = ok(
        &mut s,
        json!({"op":"select","object":"a","select":{"none":true}}),
    );
    assert_eq!(r["selection"]["count"], 0);
    let e = err(
        &mut s,
        json!({"op":"select","object":"a","select":{"faces":[12]}}),
    );
    assert_eq!(e["code"], "face_not_found");
    assert_eq!(
        e["message"],
        "face 12 does not exist; mesh 'a' has 6 faces (ids 0..5)"
    );
    let e = err(
        &mut s,
        json!({"op":"select","object":"a","select":{"vertices":[8]}}),
    );
    assert_eq!(e["code"], "vertex_not_found");
    let e = err(
        &mut s,
        json!({"op":"select","object":"a","select":{"faces_facing":[0,0,0]}}),
    );
    assert_eq!(e["field"], "faces_facing");
    let e = err(
        &mut s,
        json!({"op":"select","object":"a","select":{"grow":1},"mode":"add"}),
    );
    assert_eq!(e["field"], "mode");
    // Selection is not recorded in history.
    assert_eq!(s.history().undo, 1);
}

#[test]
fn grow_and_shrink() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":5,"ny":5}),
    );
    // Centre face of a 5x5 grid is row 2, col 2.
    ok(
        &mut s,
        json!({"op":"select","object":"g","select":{"faces":[12]}}),
    );
    let r = ok(
        &mut s,
        json!({"op":"select","object":"g","select":{"grow":1}}),
    );
    assert_eq!(r["selection"]["count"], 9);
    let r = ok(
        &mut s,
        json!({"op":"select","object":"g","select":{"grow":5}}),
    );
    assert_eq!(r["selection"]["count"], 25);
    ok(
        &mut s,
        json!({"op":"select","object":"g","select":{"faces":[6,7,8,11,12,13,16,17,18]}}),
    );
    let r = ok(
        &mut s,
        json!({"op":"select","object":"g","select":{"shrink":1}}),
    );
    assert_eq!(ids(&r["selection"]["ids"]), vec![12]);
    ok(
        &mut s,
        json!({"op":"select","object":"g","select":{"vertices":[14]}}),
    );
    let r = ok(
        &mut s,
        json!({"op":"select","object":"g","select":{"grow":1}}),
    );
    assert_eq!(r["selection"]["count"], 5);
    let r = ok(
        &mut s,
        json!({"op":"select","object":"g","select":{"shrink":1}}),
    );
    assert_eq!(ids(&r["selection"]["ids"]), vec![14]);
}

#[test]
fn transform_selection_and_object() {
    let mut s = Session::new();
    cube(&mut s, "a");
    // No target, nothing selected: the whole object moves, with a warning;
    // an explicit "selection" target still needs a selection.
    let r = ok(
        &mut s,
        json!({"op":"transform","object":"a","translate":[0,1,0]}),
    );
    assert!(
        r["warnings"][0].as_str().unwrap().contains("whole object"),
        "{r}"
    );
    assert_eq!(r["stats"]["bbox"]["min"][1], 0.5);
    ok(&mut s, json!({"op":"undo"}));
    let e = err(
        &mut s,
        json!({"op":"transform","object":"a","target":"selection","translate":[0,1,0]}),
    );
    assert_eq!(e["code"], "empty_selection");
    ok(
        &mut s,
        json!({"op":"select","object":"a","select":{"faces_facing":[0,1,0]}}),
    );
    let r = ok(
        &mut s,
        json!({"op":"transform","object":"a","translate":[0,0.5,0]}),
    );
    assert_eq!(r["moved_vertices"], 4);
    assert_eq!(r["changed_objects"], json!(["a"]));
    let b = mesh(&s, "a").bounding_box().unwrap();
    assert_eq!((b.min[1], b.max[1]), (-0.5, 1.0));
    // Scale the top face about its centroid.
    ok(
        &mut s,
        json!({"op":"transform","object":"a","faces":[3],"scale":0.5}),
    );
    let b = mesh(&s, "a").bounding_box().unwrap();
    assert_eq!(b.size(), [1.0, 1.5, 1.0]);
    let top = mesh(&s, "a").face_centroid(FaceId::new(3));
    assert!((top[0].abs() + top[2].abs()) < 1e-6 && (top[1] - 1.0).abs() < 1e-6);
    // Rotate the whole object 90 degrees about Y about the origin: +X -> -Z.
    ok(
        &mut s,
        json!({"op":"transform","object":"a","target":"object","rotate_deg":[0,90,0],"pivot":"origin"}),
    );
    let n = mesh(&s, "a").face_normal(FaceId::new(5));
    // (Tilted by the earlier top scale, but now facing -Z.)
    assert!(n[0].abs() < 1e-5 && n[2] < -0.9, "{n:?}");
    ok(
        &mut s,
        json!({"op":"transform","object":"a","vertices":[0],"translate":[-1,0,0],"pivot":[0,0,0]}),
    );
    mesh(&s, "a").validate().unwrap();
    let e = err(
        &mut s,
        json!({"op":"transform","object":"a","target":"object"}),
    );
    assert_eq!(e["field"], "transform");
    let e = err(
        &mut s,
        json!({"op":"transform","object":"a","faces":[1],"vertices":[1],"scale":2}),
    );
    assert_eq!(e["code"], "invalid_argument");
    let e = err(
        &mut s,
        json!({"op":"transform","object":"a","faces":[9],"scale":2}),
    );
    assert_eq!(e["code"], "face_not_found");
    assert_eq!(s.history().undo, 5);
}

#[test]
fn delete_faces_reports_ids_and_keeps_ids_stable() {
    let mut s = Session::new();
    cube(&mut s, "a");
    ok(
        &mut s,
        json!({"op":"select","object":"a","select":{"faces_facing":[0,1,0]}}),
    );
    let r = ok(&mut s, json!({"op":"delete_faces","object":"a"}));
    assert_eq!(r["deleted_faces"], json!([3]));
    assert!(r.get("deleted_vertices").is_none());
    assert_eq!(r["counts"], json!({"vertices":8,"edges":12,"faces":5}));
    assert_eq!(r["selection"]["count"], 0);
    let q = ok(
        &mut s,
        json!({"op":"query","object":"a","include":["counts","validate"]}),
    );
    assert_eq!(q["query"]["counts"]["boundary_loops"], 1);
    assert_eq!(q["query"]["validate"]["valid"], true);
    // Face 5 is still face 5.
    let n = mesh(&s, "a").face_normal(FaceId::new(5));
    assert_eq!(n, [1.0, 0.0, 0.0]);
    let e = err(
        &mut s,
        json!({"op":"delete_faces","object":"a","faces":[3]}),
    );
    assert_eq!(e["code"], "face_not_found");
    assert!(e["message"]
        .as_str()
        .unwrap()
        .contains("some ids were deleted"));
    let e = err(&mut s, json!({"op":"delete_faces","object":"a"}));
    assert_eq!(e["code"], "empty_selection");
    // Deleting all faces removes all vertices.
    let r = ok(
        &mut s,
        json!({"op":"delete_faces","object":"a","faces":[0,1,2,4,5]}),
    );
    assert_eq!(ids(&r["deleted_vertices"]), (0..8).collect::<Vec<_>>());
    assert_eq!(r["counts"], json!({"vertices":0,"edges":0,"faces":0}));
}

#[test]
fn query_items() {
    let mut s = Session::new();
    cube(&mut s, "a");
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g"}),
    );
    let r = ok(&mut s, json!({"op":"query","include":["objects"]}));
    let objs = r["query"]["objects"].as_array().unwrap();
    assert_eq!(objs.len(), 2);
    assert_eq!(objs[0]["name"], "a");
    let r = ok(&mut s, json!({"op":"query","object":"a"}));
    assert_eq!(r["query"]["counts"]["triangles"], 12);
    assert_eq!(r["query"]["counts"]["shells"], 1);
    assert_eq!(r["query"]["bbox"]["size"], json!([1.0, 1.0, 1.0]));
    assert!(r["query"].get("faces").is_none());
    let r = ok(
        &mut s,
        json!({"op":"query","object":"a","include":["faces"],"faces":[3]}),
    );
    let f = &r["query"]["faces"][0];
    assert_eq!(f["normal"], json!([0.0, 1.0, 0.0]));
    assert_eq!(f["centroid"], json!([0.0, 0.5, 0.0]));
    assert_eq!(f["area"], 1.0);
    assert_eq!(f["vertices"].as_array().unwrap().len(), 4);
    let r = ok(
        &mut s,
        json!({"op":"query","object":"a","include":["faces"],"limit":2}),
    );
    assert_eq!(r["query"]["faces"].as_array().unwrap().len(), 2);
    assert_eq!(r["query"]["truncated"], true);
    ok(
        &mut s,
        json!({"op":"select","object":"a","select":{"faces":[3]}}),
    );
    let r = ok(
        &mut s,
        json!({"op":"query","object":"a","include":["vertices","selection"]}),
    );
    assert_eq!(r["query"]["vertices"].as_array().unwrap().len(), 4);
    assert!(r["query"]["vertices"]
        .as_array()
        .unwrap()
        .iter()
        .all(|v| v["position"][1] == 0.5));
    // Without an object, counts is a scene-table column; per-face detail
    // needs one object.
    let r = ok(&mut s, json!({"op":"query","include":["counts"]}));
    assert_eq!(r["query"]["scene"][0]["tris"], 12);
    let e = err(&mut s, json!({"op":"query","include":["faces"]}));
    assert_eq!(e["field"], "include");
    assert_eq!(s.history().undo, 2);
}

#[test]
fn import_export_roundtrip() {
    let mut s = Session::new();
    cube(&mut s, "a");
    let r = ok(&mut s, json!({"op":"export_glb"}));
    let b64 = r["glb_base64"].as_str().unwrap().to_string();
    assert!(r["glb_bytes"].as_u64().unwrap() > 100);
    let r = ok(&mut s, json!({"op":"import_gltf","data":b64,"name":"b"}));
    assert_eq!(r["created_objects"], json!(["b"]));
    assert_eq!(r["counts"], json!({"vertices":8,"edges":18,"faces":12}));
    let r = ok(
        &mut s,
        json!({"op":"import_gltf","data":format!("data:model/gltf-binary;base64,{b64}")}),
    );
    assert_eq!(r["created_objects"], json!(["a.1"]));
    let e = err(&mut s, json!({"op":"import_gltf","data":b64,"name":"b"}));
    assert_eq!(e["code"], "object_exists");
    let e = err(&mut s, json!({"op":"import_gltf","data":"!!!"}));
    assert_eq!(e["field"], "data");
    let e = err(&mut s, json!({"op":"import_gltf","data":"aGVsbG8="}));
    assert_eq!(e["code"], "import");
    let r = ok(
        &mut s,
        json!({"op":"import_obj","data":"diAwIDAgMAp2IDEgMCAwCnYgMSAxIDAKdiAwIDEgMApmIDEgMiAzIDQK","name":"quad"}),
    );
    assert_eq!(r["counts"], json!({"vertices":4,"edges":4,"faces":1}));
    let r = ok(&mut s, json!({"op":"export_glb","objects":["quad","b"]}));
    assert!(r["glb_bytes"].as_u64().unwrap() > 0);
    let e = err(&mut s, json!({"op":"export_glb","objects":["zzz"]}));
    assert_eq!(e["code"], "unknown_object");
    assert_eq!(s.history().undo, 4);
}

#[test]
fn import_skinned_creates_skeletons_and_undo_removes_them() {
    use crate::skin::{Influence, SkinWeights};
    let mut m = Mesh::cube(1.0);
    let mut w = SkinWeights::new(m.vertex_slots());
    for v in 0..m.vertex_slots() {
        w.set(
            v,
            &[Influence {
                bone: 0,
                weight: 1.0,
            }],
        )
        .unwrap();
    }
    m.set_skin_weights(w).unwrap();
    let mut scene = Scene::new();
    let sk = scene.add_skeleton(Skeleton::with_root("Root"));
    scene.add_object("body", m, Some(sk));
    scene.add_object("hat", Mesh::cube(0.5), None);
    let glb = gltf::export_glb(&scene).unwrap();
    let mut s = Session::new();
    let r = ok(
        &mut s,
        json!({"op":"import_gltf","data":base64::encode(&glb),"name":"hero"}),
    );
    assert_eq!(r["created_objects"], json!(["hero/body", "hero/hat"]));
    let q = ok(&mut s, json!({"op":"query","include":["objects"]}));
    assert_eq!(q["query"]["skeletons"], json!([{"name":"hero","bones":1}]));
    assert_eq!(
        s.object("hero/body").unwrap().skeleton.as_deref(),
        Some("hero")
    );
    let r = ok(&mut s, json!({"op":"export_glb"}));
    let back = gltf::import(&base64::decode(r["glb_base64"].as_str().unwrap()).unwrap()).unwrap();
    assert_eq!(back.skeletons.len(), 1);
    ok(&mut s, json!({"op":"undo"}));
    assert!(s.objects().is_empty());
    assert!(s.skeleton("hero").is_none());
    ok(&mut s, json!({"op":"redo"}));
    assert_eq!(s.objects().len(), 2);
    assert!(s.skeleton("hero").is_some());
}

#[test]
fn undo_redo() {
    let mut s = Session::new();
    let e = err(&mut s, json!({"op":"undo"}));
    assert_eq!(e["code"], "nothing_to_undo");
    cube(&mut s, "a");
    let p0 = mesh(&s, "a").positions().to_vec();
    ok(
        &mut s,
        json!({"op":"select","object":"a","select":{"faces":[3]}}),
    );
    ok(
        &mut s,
        json!({"op":"transform","object":"a","translate":[0,1,0]}),
    );
    let p1 = mesh(&s, "a").positions().to_vec();
    ok(
        &mut s,
        json!({"op":"delete_faces","object":"a","faces":[0]}),
    );
    assert_eq!(mesh(&s, "a").num_faces(), 5);
    let r = ok(&mut s, json!({"op":"undo"}));
    assert_eq!(r["reverted"], json!(["delete_faces a"]));
    assert_eq!(r["changed_objects"], json!(["a"]));
    assert_eq!(mesh(&s, "a").num_faces(), 6);
    let r = ok(&mut s, json!({"op":"undo"}));
    assert_eq!(r["history"], json!({"undo":1,"redo":2}));
    assert_eq!(mesh(&s, "a").positions(), &p0[..]);
    // Selection restored with the geometry.
    assert_eq!(s.object("a").unwrap().selection.ids, vec![3]);
    let r = ok(&mut s, json!({"op":"redo","steps":5}));
    assert_eq!(r["reapplied"], json!(["transform a", "delete_faces a"]));
    assert!(r.get("reverted").is_none());
    assert!(r["warnings"][0].as_str().unwrap().contains("only 2"));
    assert_eq!(mesh(&s, "a").positions(), &p1[..]);
    assert_eq!(mesh(&s, "a").num_faces(), 5);
    let e = err(&mut s, json!({"op":"redo"}));
    assert_eq!(e["code"], "nothing_to_redo");
    // Undo all the way removes the object; a new command clears redo.
    let r = ok(&mut s, json!({"op":"undo","steps":3}));
    assert_eq!(r["deleted_objects"], json!(["a"]));
    assert!(s.objects().is_empty());
    cube(&mut s, "b");
    assert_eq!(s.history(), HistoryInfo { undo: 1, redo: 0 });
    // delete_object / undo restores the object in place.
    cube(&mut s, "c");
    ok(&mut s, json!({"op":"delete_object","object":"b"}));
    assert_eq!(s.objects().len(), 1);
    ok(&mut s, json!({"op":"undo"}));
    let names: Vec<&str> = s.objects().iter().map(|o| o.name.as_str()).collect();
    assert_eq!(names, ["b", "c"]);
    for o in s.objects() {
        o.mesh.validate().unwrap();
    }
}

#[test]
fn undo_memory_cap_and_step_limit() {
    let mut s = Session::with_options(SessionOptions {
        max_faces: DEFAULT_MAX_FACES,
        undo_memory_cap: 1 << 20,
        undo_max_steps: 3,
        ..Default::default()
    });
    for i in 0..5 {
        cube(&mut s, &format!("c{i}"));
    }
    assert_eq!(s.history().undo, 3);
    // A step bigger than the cap is not kept, but the command still applies.
    let r = ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"big","nx":200,"ny":200}),
    );
    assert_eq!(r["counts"]["faces"], 40000);
    assert!(s.history_bytes() <= 1 << 20);
    ok(
        &mut s,
        json!({"op":"select","object":"big","select":{"all":true}}),
    );
    ok(&mut s, json!({"op":"delete_faces","object":"big"}));
    assert!(s.history_bytes() <= 1 << 20, "{}", s.history_bytes());
}

#[test]
fn edit_ops_keep_mesh_valid_or_report_not_implemented() {
    let mut s = Session::new();
    cube(&mut s, "a");
    ok(
        &mut s,
        json!({"op":"select","object":"a","select":{"faces":[3]}}),
    );
    let before = s.object("a").unwrap().clone();
    let undo = s.history().undo;
    for cmd in [
        json!({"op":"extrude","object":"a","distance":0.2}),
        json!({"op":"loop_cut","object":"a","edge":[0,2]}),
        json!({"op":"subdivide","object":"a"}),
        json!({"op":"mirror","object":"a","axis":"x"}),
        json!({"op":"merge_by_distance","object":"a","distance":0.001}),
    ] {
        let out: Value = serde_json::from_str(&s.apply_json(&cmd.to_string())).unwrap();
        if out["ok"] == true {
            // The op has been wired in: it must keep the mesh valid.
            s.object("a").unwrap().mesh.validate().unwrap();
            continue;
        }
        let e = &out["error"];
        assert_eq!(e["code"], "not_implemented", "{cmd}: {e}");
        assert_eq!(s.object("a").unwrap(), &before);
        assert_eq!(s.history().undo, undo);
    }
    // Argument checks run before the op.
    let e = err(&mut s, json!({"op":"loop_cut","object":"a","edge":[0,7]}));
    assert_eq!(e["code"], "edge_not_found");
    let e = err(
        &mut s,
        json!({"op":"extrude","object":"a","faces":[999999],"distance":1}),
    );
    assert_eq!(e["code"], "face_not_found");
    let e = err(&mut s, json!({"op":"subdivide","object":"a","levels":9}));
    assert_eq!(e["field"], "levels");
    let e = err(
        &mut s,
        json!({"op":"merge_by_distance","object":"a","distance":0}),
    );
    assert_eq!(e["field"], "distance");
}

#[test]
fn batch_stops_at_first_failure() {
    let mut s = Session::new();
    let out: Value = serde_json::from_str(&s.apply_json(
        r#"[{"op":"create_primitive","kind":"cube","name":"a"},
            {"op":"select","object":"a","select":{"faces_facing":[0,1,0]}},
            {"op":"transform","object":"zz","translate":[0,1,0]},
            {"op":"delete_object","object":"a"}]"#,
    ))
    .unwrap();
    assert_eq!(out["ok"], false);
    assert_eq!(out["failed_index"], 2);
    assert_eq!(out["results"].as_array().unwrap().len(), 2);
    assert_eq!(out["error"]["code"], "unknown_object");
    assert!(s.object("a").is_some());
}

#[test]
fn command_json_roundtrip() {
    let cmds = vec![
        Command::CreatePrimitive {
            kind: PrimitiveKind::Cylinder,
            name: Some("p".into()),
            size: None,
            radius: Some(0.5),
            minor_radius: None,
            height: Some(2.0),
            segments: Some(8),
            rings: None,
            capped: Some(false),
            nx: None,
            ny: None,
            size_x: None,
            size_y: None,
            center: Some([1.0, 2.0, 3.0]),
            subdivisions: None,
            fill: None,
        },
        Command::Select {
            object: "p".into(),
            select: Selector::FacesFacing {
                dir: [0.0, 1.0, 0.0],
                within_deg: 5.0,
            },
            mode: SelectMode::Add,
        },
        Command::Select {
            object: "p".into(),
            select: Selector::InBox {
                bbox: BoxArg {
                    min: [0.0; 3],
                    max: [1.0; 3],
                },
                domain: Domain::Vertices,
            },
            mode: SelectMode::Replace,
        },
        Command::Select {
            object: "p".into(),
            select: Selector::Grow(2),
            mode: SelectMode::Replace,
        },
        Command::Transform {
            object: "p".into(),
            target: Some(Target::Object),
            faces: None,
            vertices: Some(vec![1, 2]),
            translate: Some([0.0, 1.0, 0.0]),
            rotate_deg: Some([0.0, 90.0, 0.0]),
            scale: Some(ScaleArg::PerAxis([1.0, 2.0, 1.0])),
            pivot: Some(Pivot::Named(PivotKind::BboxCenter)),
            proportional: None,
        },
        Command::Transform {
            object: "p".into(),
            target: None,
            faces: None,
            vertices: None,
            translate: None,
            rotate_deg: None,
            scale: Some(ScaleArg::Uniform(2.0)),
            pivot: Some(Pivot::Point([1.0, 0.0, 0.0])),
            proportional: None,
        },
        Command::DeleteFaces {
            object: "p".into(),
            faces: Some(vec![1]),
            keep_isolated_vertices: true,
        },
        Command::Query {
            object: Some("p".into()),
            objects: None,
            include: Some(vec![QueryItem::Faces, QueryItem::Validate]),
            faces: None,
            vertices: None,
            limit: Some(3),
        },
        Command::LoopCut {
            object: "p".into(),
            edge: Some([0, 1]),
            select: None,
            cuts: Some(2),
        },
        Command::Undo { steps: None },
        Command::ExportGlb {
            objects: Some(vec!["p".into()]),
            normals: Some(NormalsArg::Flat),
            angle_deg: None,
            path: Some("out/p.glb".into()),
            apply_modifiers: None,
            pose_clip: None,
            animations: None,
            morph_normals: None,
            max_influences: None,
            include_hidden: None,
            instancing: None,
        },
        Command::Displace {
            object: "p".into(),
            noise: NoiseArg {
                seed: Some(7),
                amplitude: Some(0.08),
                ..Default::default()
            },
            faces: None,
            vertices: None,
        },
        Command::Join {
            objects: vec!["a".into(), "b".into()],
            name: Some("ab".into()),
            keep_sources: true,
        },
    ];
    for c in cmds {
        let s = serde_json::to_string(&c).unwrap();
        let back: Command = serde_json::from_str(&s).unwrap();
        assert_eq!(back, c, "{s}");
    }
    // Optional fields are omitted when serialising.
    let s = serde_json::to_string(&Command::Undo { steps: None }).unwrap();
    assert_eq!(s, r#"{"op":"undo"}"#);
}

/// Scripted session: cube -> select top -> transform -> export -> import -> query.
#[test]
fn scripted_session() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"box","size":2}),
    );
    let r = ok(
        &mut s,
        json!({"op":"select","object":"box","select":{"faces_facing":[0,1,0]}}),
    );
    assert_eq!(r["selection"]["count"], 1);
    let r = ok(
        &mut s,
        json!({"op":"transform","object":"box","translate":[0,1,0],"scale":[0.5,1,0.5]}),
    );
    assert_eq!(r["moved_vertices"], 4);
    let r = ok(&mut s, json!({"op":"export_glb","objects":["box"]}));
    let glb = r["glb_base64"].as_str().unwrap().to_string();
    ok(&mut s, json!({"op":"delete_object","object":"box"}));
    let r = ok(&mut s, json!({"op":"import_gltf","data":glb,"name":"box2"}));
    assert_eq!(r["object"], "box2");
    let r = ok(
        &mut s,
        json!({"op":"query","object":"box2","include":["counts","bbox","validate"]}),
    );
    let q = &r["query"];
    assert_eq!(q["counts"]["vertices"], 8);
    assert_eq!(q["counts"]["faces"], 12); // glTF stores triangles
    assert_eq!(q["counts"]["boundary_loops"], 0);
    assert_eq!(q["validate"]["valid"], true);
    assert_eq!(q["bbox"]["max"][1], 2.0);
    assert_eq!(q["bbox"]["size"], json!([2.0, 3.0, 2.0]));
    // The frustum's top is narrower.
    let r = ok(
        &mut s,
        json!({"op":"select","object":"box2","select":{"in_box":{"min":[-9,1.9,-9],"max":[9,9,9]},"domain":"vertices"}}),
    );
    assert_eq!(r["selection"]["count"], 4);
    let r = ok(
        &mut s,
        json!({"op":"query","object":"box2","include":["vertices"]}),
    );
    for v in r["query"]["vertices"].as_array().unwrap() {
        assert_eq!(v["position"][0].as_f64().unwrap().abs(), 0.5);
    }
    assert_eq!(s.history().undo, 4); // export, select, query are not recorded
}

#[test]
fn preview_buffers_flat_and_smooth() {
    let mut s = Session::new();
    cube(&mut s, "a");
    let b = s.preview_buffers("a", true).unwrap();
    assert_eq!(b.tri_faces.len(), 12);
    assert_eq!(b.indices.len(), 36);
    assert_eq!(b.positions.len(), 36 * 3);
    assert_eq!(b.uvs.as_ref().unwrap().len(), 36 * 2);
    assert_eq!(b.tri_faces[6], 3);
    assert_eq!(&b.normals[18 * 3..18 * 3 + 3], &[0.0, 1.0, 0.0]);
    let b = s.preview_buffers("a", false).unwrap();
    assert_eq!(b.positions.len(), 8 * 3);
    assert_eq!(b.indices.len(), 36);
    assert!(b.uvs.is_none());
    assert!(s.preview_buffers("zz", true).is_none());
}

fn doc_examples() -> Vec<String> {
    let doc = include_str!("../../../../docs/command-api.md");
    let mut out = Vec::new();
    let mut cur: Option<String> = None;
    for line in doc.lines() {
        match (&mut cur, line.trim_end()) {
            (None, "```json") => cur = Some(String::new()),
            (Some(c), "```") => {
                out.push(std::mem::take(c));
                cur = None;
            }
            (Some(c), l) => {
                c.push_str(l);
                c.push('\n');
            }
            _ => {}
        }
    }
    out
}

#[test]
fn every_command_has_a_parsing_doc_example() {
    let mut seen = std::collections::BTreeSet::new();
    for ex in doc_examples() {
        let v: Value = serde_json::from_str(&ex).unwrap_or_else(|e| panic!("{e}: {ex}"));
        let list = match v {
            Value::Array(a) => a,
            v => vec![v],
        };
        for mut c in list {
            // Keys every command accepts (schema::COMMON_FIELDS) are taken
            // off before parsing, as apply_json does.
            if let Some(m) = c.as_object_mut() {
                for f in schema::COMMON_FIELDS {
                    m.remove(f.name);
                }
            }
            let cmd: Command =
                serde_json::from_value(c.clone()).unwrap_or_else(|e| panic!("{e}: {c}"));
            assert!(ALL_OPS.contains(&cmd.op_name()));
            seen.insert(cmd.op_name());
        }
    }
    for op in ALL_OPS {
        assert!(
            seen.contains(op),
            "docs/command-api.md has no example for {op}"
        );
    }
}

/// Examples that carry on from one whose op this build lacks: the plate's
/// drilled hole (`boolean`), the arm's and sleeve's skin (`weights`) and the fur grown
/// from an image (`png`). Always false with those features on.
fn builds_on_a_missing_op(ex: &str) -> bool {
    let any = |keys: &[&str]| keys.iter().any(|k| ex.contains(k));
    (cfg!(not(feature = "boolean"))
        && any(&[
            r#""object":"plate","select":{"tag":"cut_wall"}"#,
            r#""op":"untag","object":"plate""#,
        ]))
        || (cfg!(not(feature = "weights"))
            && any(&[
                r#""op":"pose","object":"arm""#,
                r#""op":"export_glb","objects":["arm"],"pose_clip":true"#,
                r#""op":"pose","skeleton":"arm_rig""#,
                r#""op":"weights_smooth","object":"arm","factor""#,
                r#""op":"weights_limit","object":"arm""#,
                r#""op":"weights_normalize","object":"arm""#,
                r#""op":"weights_clean","object":"arm""#,
                r#""op":"weights_adjust","object":"arm""#,
                r#""op":"weights_mirror","object":"arm""#,
                r#""op":"constraint_remove","object":"arm""#,
                r#""op":"vertex_group_assign","object":"sleeve""#,
                r#""op":"vertex_group_remove_from","object":"sleeve""#,
            ]))
        || (cfg!(not(feature = "png"))
            && any(&[
                r#""op":"hair_clump","object":"fur""#,
                r#""op":"hair_comb","object":"fur""#,
            ]))
}

#[test]
fn doc_examples_run_in_sequence() {
    // The examples are written to run top to bottom against one session.
    let mut s = Session::new();
    let mut failed = Vec::new();
    for ex in doc_examples() {
        let out: Value = serde_json::from_str(&s.apply_json(&ex)).unwrap();
        if out["ok"] == true {
            continue;
        }
        let code = out["error"]["code"].as_str().unwrap_or_default();
        let op: Value = serde_json::from_str(&ex).unwrap();
        // Stubbed ops, ops whose cargo feature is off, and the placeholder
        // glTF, font and image bytes (and a font or image path, which only the
        // CLI reads).
        let expected = code == "not_implemented"
            || code == "unsupported_op"
            || (op["op"] == "import_gltf" && code == "invalid_argument")
            || (op["op"] == "import_ply" && code == "invalid_argument")
            || (op["op"] == "load_font" && code == "invalid_argument")
            || (op["op"] == "load_image" && code == "invalid_argument")
            || builds_on_a_missing_op(&ex);
        if !expected {
            failed.push(format!("{ex} -> {out}"));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

#[cfg(feature = "boolean")]
#[test]
fn boolean_command() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"a","size":2}),
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"b","size":2,"center":[1,1,0]}),
    );
    let out = ok(
        &mut s,
        json!({"op":"boolean","object":"a","with":"b","mode":"difference"}),
    );
    assert_eq!(out["renumbered"], true);
    let m = &s.object("a").unwrap().mesh;
    m.validate().unwrap();
    assert!(m.boundary_loops().is_empty());
    assert_eq!(
        s.object("b").unwrap().mesh.num_faces(),
        6,
        "with is unchanged"
    );
    // Undo restores the cube.
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(s.object("a").unwrap().mesh.num_faces(), 6);
    // No-op warning.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"far","center":[9,0,0]}),
    );
    let out = ok(
        &mut s,
        json!({"op":"boolean","object":"a","with":"far","mode":"difference"}),
    );
    assert!(
        out["warnings"][0].as_str().unwrap().contains("B misses A"),
        "{out}"
    );
    // Open operand: structured error, mesh untouched.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g"}),
    );
    let e = err(
        &mut s,
        json!({"op":"boolean","object":"a","with":"g","mode":"union"}),
    );
    assert_eq!(e["code"], "invalid_argument", "{e}");
    assert_eq!(e["field"], "with");
    assert!(e["hint"].as_str().unwrap().contains("solidify"), "{e}");
    let e = err(
        &mut s,
        json!({"op":"boolean","object":"g","with":"a","mode":"union"}),
    );
    assert_eq!(e["code"], "invalid_argument");
    assert_eq!(e["field"], "object");
    let e = err(
        &mut s,
        json!({"op":"boolean","object":"a","with":"b","mode":"xor"}),
    );
    assert_eq!(e["code"], "parse");
}

#[cfg(feature = "uv")]
#[test]
fn uv_unwrap_command() {
    let mut s = Session::new();
    let out: Value = serde_json::from_str(
        &s.apply_json(r#"{"op":"create_primitive","kind":"cube","name":"box"}"#),
    )
    .unwrap();
    assert_eq!(out["ok"], true);
    // The cube primitive's generated uv0 is replaced without a warning.
    let out: Value =
        serde_json::from_str(&s.apply_json(r#"{"op":"uv_unwrap","object":"box","margin":0.01}"#))
            .unwrap();
    assert_eq!(out["ok"], true, "{out}");
    let r = &out["result"];
    assert_eq!(r["uv"]["flipped"], 0);
    assert_eq!(r["uv"]["layer"], "uv0");
    assert!(r["uv"]["charts"].as_u64().unwrap() >= 1);
    assert!(
        !r["warnings"].to_string().contains("already had UVs"),
        "{r}"
    );
    // Unwrapping again replaces the unwrap: that warns.
    let out: Value =
        serde_json::from_str(&s.apply_json(r#"{"op":"uv_unwrap","object":"box","margin":0.01}"#))
            .unwrap();
    assert!(out["result"]["warnings"][0]
        .as_str()
        .unwrap()
        .contains("already had UVs"));
    assert_eq!(r["counts"]["faces"], 6);
    // Seams mode with seams that cut nothing: single-chart warning.
    let out: Value = serde_json::from_str(&s.apply_json(
        r#"{"op":"uv_unwrap","object":"box","method":"seams","layer":"uv1","seams":[[0,4]]}"#,
    ))
    .unwrap();
    assert_eq!(out["ok"], true, "{out}");
    let w = out["result"]["warnings"].to_string();
    assert!(!w.contains("already had UVs"), "{w}");
    // A closed cube cannot be one disk chart, so the seams mode still splits;
    // the single-chart warning only fires when one chart results.
    let charts = out["result"]["uv"]["charts"].as_u64().unwrap();
    assert_eq!(charts == 1, w.contains("single chart"), "{w}");
    // Bad input is rejected without changes.
    for bad in [
        r#"{"op":"uv_unwrap","object":"box","margin":0.5}"#,
        r#"{"op":"uv_unwrap","object":"box","seams":[[0,7]]}"#,
        r#"{"op":"uv_unwrap","object":"box","layer":"normal"}"#,
        r#"{"op":"uv_unwrap","object":"box","method":"lscm"}"#,
        r#"{"op":"uv_unwrap","object":"box","method":"project","angle_limit_deg":0}"#,
        r#"{"op":"uv_unwrap","object":"box","method":"project","area_weight":2}"#,
        r#"{"op":"uv_unwrap","object":"box","quality":"best"}"#,
    ] {
        let out: Value = serde_json::from_str(&s.apply_json(bad)).unwrap();
        assert_eq!(out["ok"], false, "{bad}");
    }
    // A margin too wide for the charts is lowered with a warning that says
    // what was kept and what to ask for (72 one-face charts: at most 0.105).
    s.apply_json(
        r#"{"op":"create_primitive","kind":"uv_sphere","name":"ball","segments":12,"rings":6}"#,
    );
    let out: Value = serde_json::from_str(&s.apply_json(
        r#"{"op":"uv_unwrap","object":"ball","method":"project","angle_limit_deg":5,"margin":0.2}"#,
    ))
    .unwrap();
    assert_eq!(out["ok"], true, "{out}");
    let w = out["result"]["warnings"].to_string();
    assert!(
        w.contains("margin 0.2 is too wide") && w.contains("packed with margin"),
        "{w}"
    );
    // Quality: standard (default) cuts the cube's 90-degree edges into six
    // squares; high keeps developable folds (fewer charts). Both stretch-free.
    let mut charts_by_q = Vec::new();
    for q in ["standard", "high"] {
        let out: Value = serde_json::from_str(&s.apply_json(&format!(
            r#"{{"op":"uv_unwrap","object":"box","quality":"{q}","layer":"uvq"}}"#
        )))
        .unwrap();
        assert_eq!(out["ok"], true, "{out}");
        let uv = &out["result"]["uv"];
        assert_eq!(uv["flipped"], 0, "{uv}");
        assert!(uv["max_stretch"].as_f64().unwrap() < 1.0001, "{q}: {uv}");
        charts_by_q.push(uv["charts"].as_u64().unwrap());
    }
    assert_eq!(charts_by_q[0], 6, "{charts_by_q:?}");
    assert!(charts_by_q[1] < 6, "{charts_by_q:?}");
    // Project mode: a cube projects into its six faces without stretch.
    let out: Value = serde_json::from_str(&s.apply_json(
        r#"{"op":"uv_unwrap","object":"box","method":"project","angle_limit_deg":66,"area_weight":0.5,"layer":"uv2"}"#,
    ))
    .unwrap();
    assert_eq!(out["ok"], true, "{out}");
    let uv = &out["result"]["uv"];
    assert_eq!(uv["charts"], 6, "{uv}");
    assert_eq!(uv["flipped"], 0);
    assert!(uv["max_stretch"].as_f64().unwrap() < 1.0001, "{uv}");
    // The face budget never blocks it: the face count does not change.
    let out: Value = serde_json::from_str(
        &s.apply_json(r#"[{"op":"set_limits","max_faces":1},{"op":"uv_unwrap","object":"box"}]"#),
    )
    .unwrap();
    assert_eq!(out["ok"], true, "{out}");
    // Undo restores the previous layer state.
    let out: Value = serde_json::from_str(&s.apply_json(r#"{"op":"undo"}"#)).unwrap();
    assert_eq!(out["ok"], true);
}

/// Without their cargo features, `boolean`, `uv_unwrap` and `decimate` still parse but
/// answer `unsupported_op` (naming the feature) before any other check.
#[cfg(any(
    not(feature = "boolean"),
    not(feature = "uv"),
    not(feature = "decimate")
))]
#[test]
fn ops_without_their_feature_are_unsupported() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"a"}),
    );
    let mut cases = Vec::new();
    if cfg!(not(feature = "boolean")) {
        cases.push((
            json!({"op":"boolean","object":"a","with":"missing","mode":"union"}),
            "boolean",
            "boolean",
        ));
    }
    if cfg!(not(feature = "uv")) {
        cases.push((
            json!({"op":"uv_unwrap","object":"missing"}),
            "uv_unwrap",
            "uv",
        ));
    }
    if cfg!(not(feature = "decimate")) {
        cases.push((
            json!({"op":"decimate","object":"a","ratio":0.5}),
            "decimate",
            "decimate",
        ));
    }
    for (cmd, op, feature) in cases {
        let out: Value = serde_json::from_str(&s.apply_json(&cmd.to_string())).unwrap();
        assert_eq!(out["ok"], false, "{out}");
        let e = &out["error"];
        assert_eq!(e["code"], "unsupported_op", "{out}");
        assert_eq!(e["op"], op);
        assert_eq!(e["feature"], feature);
        assert!(e["hint"].as_str().unwrap().contains(feature));
        assert!(e["message"]
            .as_str()
            .unwrap()
            .contains("nothing was changed"));
    }
}

#[cfg(feature = "decimate")]
#[test]
fn decimate_command() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"a","segments":32,"rings":16}),
    );
    let before = mesh(&s, "a").clone();
    let tris = before.triangulate().len();
    let r = ok(&mut s, json!({"op":"decimate","object":"a","ratio":0.5}));
    assert!(r["counts"]["faces"].as_u64().unwrap() as usize <= tris / 2);
    mesh(&s, "a").validate().unwrap();
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(mesh(&s, "a"), &before);
    let r = ok(
        &mut s,
        json!({"op":"decimate","object":"a","triangles":100}),
    );
    assert_eq!(r["counts"]["faces"], 100);
    // Locked vertices keep their position.
    ok(&mut s, json!({"op":"undo"}));
    let p0 = before.position(VertId::new(0));
    ok(
        &mut s,
        json!({"op":"decimate","object":"a","triangles":60,"lock_vertices":[0]}),
    );
    let m = mesh(&s, "a");
    assert!(m.vertices().any(|v| m.position(v) == p0));
    // Argument checks.
    for cmd in [
        json!({"op":"decimate","object":"a"}),
        json!({"op":"decimate","object":"a","ratio":0.5,"triangles":10}),
        json!({"op":"decimate","object":"a","ratio":0}),
    ] {
        assert_eq!(err(&mut s, cmd)["field"], "ratio");
    }
    let e = err(&mut s, json!({"op":"decimate","object":"a","error":-1}));
    assert_eq!(e["field"], "error");
    let e = err(
        &mut s,
        json!({"op":"decimate","object":"a","ratio":0.5,"lock_vertices":[999999]}),
    );
    assert_eq!(e["code"], "vertex_not_found");
    // No-op target warns.
    let r = ok(&mut s, json!({"op":"decimate","object":"a","ratio":1}));
    assert!(
        r["warnings"][0]
            .as_str()
            .unwrap()
            .contains("nothing to decimate"),
        "{r}"
    );
    ok(&mut s, json!({"op":"undo"}));
    // Materials stay on their faces.
    ok(
        &mut s,
        json!({"op":"select","object":"a","select":{"faces_facing":[0,1,0],"within_deg":60}}),
    );
    ok(
        &mut s,
        json!({"op":"set_material","object":"a","name":"top","target":"selection"}),
    );
    let m = mesh(&s, "a");
    let mat = |m: &Mesh| -> Vec<i32> {
        let l = m
            .attr(crate::attr::AttrDomain::Face, "material")
            .and_then(|l| l.as_i32())
            .expect("i32 material layer");
        m.faces().map(|f| l[f.index()]).collect()
    };
    let before: std::collections::BTreeSet<i32> = mat(m).into_iter().collect();
    assert!(before.len() >= 2, "{before:?}");
    ok(&mut s, json!({"op":"decimate","object":"a","ratio":0.3}));
    let m = mesh(&s, "a");
    let after: std::collections::BTreeSet<i32> = mat(m).into_iter().collect();
    assert_eq!(before, after);
    // Faces near the top keep the top material.
    let top = *before.iter().max().unwrap();
    for (f, id) in m.faces().zip(mat(m)) {
        if m.face_centroid(f)[1] > 0.4 {
            assert_eq!(id, top, "face near the top lost its material");
        }
    }
}

#[test]
fn cube_size_per_axis() {
    let mut s = Session::new();
    let r = ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"b","size":[2,0.5,1],"center":[0,0.25,0]}),
    );
    assert_eq!(r["stats"]["bbox"]["size"], json!([2.0, 0.5, 1.0]));
    assert_eq!(r["stats"]["bbox"]["min"][1], 0.0);
    // A number is still a cube, bit for bit what it was.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c","size":0.3}),
    );
    assert_eq!(
        s.object("c").unwrap().mesh.positions(),
        crate::Mesh::cube(0.3).positions()
    );
    let e = err(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"d","size":[1,0,1]}),
    );
    assert_eq!(e["field"], "size");
    let e = err(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"d","size":[1,1]}),
    );
    assert_eq!(e["code"], "parse");
}

#[test]
fn query_volume_area_closed() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"b","size":[2,3,4]}),
    );
    let r = ok(
        &mut s,
        json!({"op":"query","object":"b","include":["volume"]}),
    );
    assert_eq!(r["query"]["volume"], 24.0);
    assert_eq!(r["query"]["area"], 52.0);
    assert_eq!(r["query"]["closed"], true);
    // "closed" alone reports only closed; "valid" is validate.
    let r = ok(
        &mut s,
        json!({"op":"query","object":"b","include":["closed","valid"]}),
    );
    assert_eq!(r["query"]["closed"], true);
    assert!(r["query"].get("volume").is_none(), "{r}");
    assert_eq!(r["query"]["validate"]["valid"], true);
    // An unknown value names its enum field.
    let e = s.apply_json(r#"{"op":"query","object":"b","include":["closd"]}"#);
    let e: Value = serde_json::from_str(&e).unwrap();
    assert_eq!(e["error"]["field"], "include", "{e}");
    let r = ok(
        &mut s,
        json!({"op":"query","object":"b","include":["area"]}),
    );
    assert_eq!(r["query"]["area"], 52.0);
    // Inside out: negative volume. Open: closed false.
    ok(
        &mut s,
        json!({"op":"transform","object":"b","target":"object","scale":[-1,1,1]}),
    );
    let r = ok(
        &mut s,
        json!({"op":"query","object":"b","include":["volume"]}),
    );
    assert_eq!(r["query"]["volume"], -24.0);
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g"}),
    );
    let r = ok(
        &mut s,
        json!({"op":"query","object":"g","include":["volume"]}),
    );
    assert_eq!(r["query"]["closed"], false);
    assert!(
        r["query"].get("volume").is_none(),
        "an open mesh has no volume"
    );
    assert_eq!(r["query"]["area"], 1.0);
}

#[test]
fn rename_object_renames_and_undo_restores_the_old_name() {
    let mut s = Session::new();
    cube(&mut s, "a");
    cube(&mut s, "other");
    ok(
        &mut s,
        json!({"op":"select","object":"a","select":{"tag":"top"}}),
    );
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"a","modifiers":[{"type":"subdivide","levels":1}]}),
    );
    let before = s.object("a").unwrap().clone();
    let undo_before = s.history().undo;
    let r = ok(
        &mut s,
        json!({"op":"rename_object","object":"a","name":"b"}),
    );
    assert_eq!(r["object"], "b", "{r}");
    assert_eq!(r["created_objects"], json!(["b"]), "{r}");
    assert_eq!(r["deleted_objects"], json!(["a"]), "{r}");
    assert_eq!(r["changed_objects"], json!(["b"]), "{r}");
    assert_eq!(r["history"]["undo"], undo_before + 1, "{r}");
    assert!(s.object("a").is_none());
    // Everything but the name stays, and the object keeps its place.
    let b = s.object("b").unwrap();
    assert_eq!(b.mesh, before.mesh);
    assert_eq!(b.selection, before.selection);
    assert_eq!(b.modifiers.entries(), before.modifiers.entries());
    assert_eq!(s.objects[0].name, "b");
    // The new name works for later commands; the old one does not.
    let t = ok(
        &mut s,
        json!({"op":"transform","object":"b","target":"object","translate":[1,0,0]}),
    );
    assert_eq!(t["object"], "b");
    let e = err(
        &mut s,
        json!({"op":"transform","object":"a","target":"object","translate":[1,0,0]}),
    );
    assert_eq!(e["code"], "unknown_object", "{e}");
    // Undo the transform, then the rename: the old name comes back.
    ok(&mut s, json!({"op":"undo"}));
    let u = ok(&mut s, json!({"op":"undo"}));
    assert_eq!(u["reverted"], json!(["rename_object a"]), "{u}");
    assert!(
        u["changed_objects"]
            .as_array()
            .unwrap()
            .contains(&json!("a")),
        "{u}"
    );
    assert_eq!(u["deleted_objects"], json!(["b"]), "{u}");
    assert!(s.object("b").is_none());
    let a = s.object("a").unwrap();
    assert_eq!(a.mesh, before.mesh);
    assert_eq!(a.selection, before.selection);
    assert_eq!(a.modifiers.entries(), before.modifiers.entries());
    assert_eq!(s.objects[0].name, "a");
    // Redo renames it again.
    let r = ok(&mut s, json!({"op":"redo"}));
    assert_eq!(r["deleted_objects"], json!(["a"]), "{r}");
    assert!(s.object("a").is_none() && s.object("b").is_some());
    assert_eq!(s.object("b").unwrap().mesh, before.mesh);
    // A batch that fails after a rename keeps the rename (like any command
    // before the failing one); undo reverts it.
    let out: Value = serde_json::from_str(
        &s.apply_json(
            &json!([
                {"op":"rename_object","object":"b","name":"c"},
                {"op":"extrude","object":"nope","distance":1}
            ])
            .to_string(),
        ),
    )
    .unwrap();
    assert_eq!(out["ok"], false, "{out}");
    ok(&mut s, json!({"op":"undo"}));
    assert!(s.object("b").is_some() && s.object("c").is_none());
}

#[test]
fn rename_object_errors_say_how_to_fix() {
    let mut s = Session::new();
    cube(&mut s, "a");
    cube(&mut s, "b");
    let undo = s.history().undo;
    // Taken by another object.
    let e = err(
        &mut s,
        json!({"op":"rename_object","object":"a","name":"b"}),
    );
    assert_eq!(e["code"], "object_exists", "{e}");
    assert_eq!(e["name"], "b", "{e}");
    // No such object (checked before the name).
    let e = err(
        &mut s,
        json!({"op":"rename_object","object":"zz","name":"b"}),
    );
    assert_eq!(e["code"], "unknown_object", "{e}");
    assert_eq!(e["available"], json!(["a", "b"]), "{e}");
    // Empty name: rejected like create_primitive's.
    for name in ["", "  "] {
        let e = err(
            &mut s,
            json!({"op":"rename_object","object":"a","name":name}),
        );
        assert_eq!(e["code"], "invalid_argument", "{e}");
        assert_eq!(e["field"], "name", "{e}");
    }
    // Missing name: a parse error naming it.
    let e = err(&mut s, json!({"op":"rename_object","object":"a"}));
    assert_eq!(e["code"], "parse", "{e}");
    assert_eq!(e["field"], "name", "{e}");
    // Its own name: nothing changes, no undo step, a warning.
    let r = ok(
        &mut s,
        json!({"op":"rename_object","object":"a","name":"a"}),
    );
    assert!(
        r["warnings"][0]
            .as_str()
            .unwrap()
            .contains("nothing changed"),
        "{r}"
    );
    assert!(r.get("deleted_objects").is_none(), "{r}");
    assert_eq!(s.history().undo, undo);
    assert!(s.object("a").is_some() && s.object("b").is_some());
}

#[test]
fn loft_section_shape_errors_name_the_section_and_key() {
    let mut s = Session::new();
    let sq = json!([[-0.5, -0.5], [0.5, -0.5], [0.5, 0.5], [-0.5, 0.5]]);
    // What an agent sent: offset as [x, z].
    let e = err(
        &mut s,
        json!({"op":"loft","name":"hull","sections":[{"y":-1.5,"scale":[0.72,0.85],"offset":[0,-0.12],"points":sq},{"y":-1,"offset":[0,-0.04]}]}),
    );
    assert_eq!(e["code"], "parse", "{e}");
    assert_eq!(e["field"], "sections[0].offset", "{e}");
    assert_eq!(e["expected"], "number[3]", "{e}");
    let m = e["message"].as_str().unwrap();
    assert!(
        m.starts_with("invalid command: sections[0].offset: ") && m.contains("length 3"),
        "{m}"
    );
    // A later section, and the other keys with two shapes.
    for (cmd, field, expected) in [
        (
            json!({"op":"loft","sections":[{"points":sq},{"y":1},{"y":2,"offset":[0,1]}]}),
            "sections[2].offset",
            "number[3]",
        ),
        (
            json!({"op":"loft","sections":[{"points":sq},{"y":1,"rotate_deg":[0,10]}]}),
            "sections[1].rotate_deg",
            "number | number[3]",
        ),
        (
            json!({"op":"loft","sections":[{"points":sq},{"y":1,"scale":[1,2,3]}]}),
            "sections[1].scale",
            "number | number[2]",
        ),
        (
            json!({"op":"loft","sections":[{"points":[[0,0,0],[1,0,0],[0,1,0]]},{"y":1}]}),
            "sections[0].points",
            "number[2][]",
        ),
        (
            json!({"op":"loft","sections":[{"points":sq},{"y":"1"}]}),
            "sections[1].y",
            "number",
        ),
    ] {
        let e = err(&mut s, cmd.clone());
        assert_eq!(e["code"], "parse", "{cmd}: {e}");
        assert_eq!(e["field"], field, "{cmd}: {e}");
        assert_eq!(e["expected"], expected, "{cmd}: {e}");
        assert!(e["message"].as_str().unwrap().contains(field), "{cmd}: {e}");
    }
    // An unknown section key is named with its section.
    let e = err(
        &mut s,
        json!({"op":"loft","sections":[{"points":sq},{"height":1}]}),
    );
    assert_eq!(e["field"], "sections[1].height", "{e}");
    // Joints get the same paths.
    let e = err(
        &mut s,
        json!({"op":"create_skeleton","name":"r","joints":[{"name":"a","head":[0,0,0]},{"name":"b","parent":"a","head":[0,1]}]}),
    );
    assert_eq!(e["field"], "joints[1].head", "{e}");
    // Valid sections parse as before (both shapes of scale and rotate_deg).
    ok(
        &mut s,
        json!({"op":"loft","name":"ok","sections":[{"points":sq,"offset":[0,0,0.1],"scale":[1,0.8]},{"y":1,"scale":0.5,"rotate_deg":15},{"y":2,"rotate_deg":[0,0,10]}]}),
    );
    assert_eq!(s.objects.len(), 1);
}

#[test]
fn rename_object_accounts_a_copy_on_write() {
    // Unshared: the rename copies nothing and its undo step is tiny.
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","segments":64,"rings":32}),
    );
    let before = s.history_bytes();
    ok(
        &mut s,
        json!({"op":"rename_object","object":"ball","name":"orb"}),
    );
    let unshared = s.history_bytes() - before;
    // (The call's own snapshot for the brief reply shares the object for a
    // moment; that copy is gone when the call returns and does not count.)
    assert!(unshared < 512, "unshared rename costs {unshared} bytes");
    // A checkpoint shares the object: the rename copies it (the name lives
    // in the shared object), and the history counts the copy.
    ok(&mut s, json!({"op":"checkpoint","name":"c"}));
    let before = s.history_bytes();
    ok(
        &mut s,
        json!({"op":"rename_object","object":"orb","name":"globe"}),
    );
    let shared = s.history_bytes() - before;
    let mesh = approx_mesh_bytes(&s.object("globe").unwrap().mesh);
    assert!(s.history_bytes() < 4 * mesh, "counted once, not per holder");
    assert!(
        shared >= mesh,
        "shared rename counted {shared} of {mesh} bytes"
    );
    // Undo and redo still work, with the copy accounted both ways.
    ok(&mut s, json!({"op":"undo"}));
    assert!(s.object("orb").is_some());
    ok(&mut s, json!({"op":"redo"}));
    assert!(s.object("globe").is_some());
}

/// The result check reads live vertices only: a deleted slot keeps its old
/// position, which must not fail a command.
#[test]
fn out_of_range_skips_deleted_vertex_slots() {
    let p = [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [5.0, 0.0, 0.0],
        [6.0, 0.0, 0.0],
        [5.0, 1.0, 0.0],
    ];
    let mut m = Mesh::from_polygons(&p, &[[0u32, 1, 2], [3, 4, 5]]).unwrap();
    m.positions_mut()[4] = [3e30, 0.0, 0.0];
    assert_eq!(out_of_range(&m), Some(3e30));
    m.delete_face(FaceId::new(1), true).unwrap();
    assert_eq!(m.positions()[4][0], 3e30, "the dead slot keeps its value");
    assert_eq!(out_of_range(&m), None);
    m.positions_mut()[1] = [0.0, f32::NAN, 0.0];
    assert!(out_of_range(&m).is_some_and(|x| x.is_nan()));
}
