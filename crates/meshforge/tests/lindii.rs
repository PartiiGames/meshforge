//! Lindii's acceptance props (a tree, a crate, a rock) and the safety
//! features she asked for: the face budget, export normals and materials,
//! degenerate-geometry errors and no-op warnings. Everything goes through
//! `Session::apply_json`, as the CLI and wasm do.

#![cfg(feature = "command")]

use meshforge::command::Session;
use serde_json::{json, Value};

fn run(s: &mut Session, cmds: Value) -> Value {
    serde_json::from_str(&s.apply_json(&cmds.to_string())).unwrap()
}

fn ok(s: &mut Session, cmd: Value) -> Value {
    let out = run(s, cmd.clone());
    assert_eq!(out["ok"], true, "{cmd} -> {out}");
    out["result"].clone()
}

fn err(s: &mut Session, cmd: Value) -> Value {
    let out = run(s, cmd.clone());
    assert_eq!(out["ok"], false, "{cmd} -> {out}");
    out["error"].clone()
}

/// Decodes the base64 GLB of an export result and parses its JSON chunk.
fn glb_json(res: &Value) -> (Vec<u8>, Value) {
    let b64 = res["glb_base64"].as_str().unwrap();
    let bytes = b64_decode(b64);
    assert_eq!(&bytes[..4], b"glTF");
    let len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    let doc: Value = serde_json::from_slice(&bytes[20..20 + len]).unwrap();
    (bytes, doc)
}

fn b64_decode(s: &str) -> Vec<u8> {
    let val = |c: u8| -> u32 {
        match c {
            b'A'..=b'Z' => (c - b'A') as u32,
            b'a'..=b'z' => (c - b'a' + 26) as u32,
            b'0'..=b'9' => (c - b'0' + 52) as u32,
            b'+' => 62,
            _ => 63,
        }
    };
    let bytes: Vec<u8> = s.bytes().filter(|&c| c != b'=').collect();
    let mut out = Vec::new();
    for chunk in bytes.chunks(4) {
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            n |= val(c) << (18 - 6 * i);
        }
        for i in 0..chunk.len() - 1 {
            out.push((n >> (16 - 8 * i)) as u8);
        }
    }
    out
}

const TREE: &str = r#"[
 {"op":"create_primitive","kind":"cylinder","name":"trunk","radius":0.12,"height":1,"segments":8},
 {"op":"create_primitive","kind":"cone","name":"leaves","radius":0.6,"height":1.4,"segments":8,"center":[0,1.4,0]},
 {"op":"displace","object":"leaves","noise":{"seed":7,"amplitude":0.08}},
 {"op":"set_material","object":"trunk","color":[0.45,0.3,0.15]},
 {"op":"set_material","object":"leaves","color":[0.2,0.55,0.2]},
 {"op":"join","objects":["trunk","leaves"],"name":"tree"},
 {"op":"export_glb","objects":["tree"],"normals":"flat","path":"out/tree.glb"}
]"#;

#[test]
fn tree_acceptance_example_runs_as_written() {
    let mut s = Session::new();
    let out: Value = serde_json::from_str(&s.apply_json(TREE)).unwrap();
    assert_eq!(out["ok"], true, "{out}");
    let results = out["results"].as_array().unwrap();
    assert_eq!(results.len(), 7);
    let join = &results[5];
    assert_eq!(join["object"], "tree");
    assert_eq!(join["created_objects"], json!(["tree"]));
    assert_eq!(join["deleted_objects"], json!(["trunk", "leaves"]));
    assert_eq!(join["counts"]["faces"], 8 + 2 + 8 + 1);
    let ex = &results[6];
    assert_eq!(ex["path"], "out/tree.glb");
    assert!(ex["glb_bytes"].as_u64().unwrap() > 500);
    let st = &ex["stats"];
    assert_eq!(st["glb_bytes"], ex["glb_bytes"]);
    // Flat: 3 glTF vertices per triangle corner fan... at least one per
    // face corner of each face (no sharing between faces).
    let corners = 8 * 4 + 2 * 8 + 8 * 3 + 8;
    assert_eq!(st["vertices"], corners);
    assert_eq!(st["tris"], 8 * 2 + 2 * 6 + 8 + 6);
    let bb = &st["bbox"];
    assert!((bb["min"][1].as_f64().unwrap() + 0.5).abs() < 1e-5);
    assert!(bb["max"][1].as_f64().unwrap() > 2.0);
    let (_, doc) = glb_json(ex);
    let mats = doc["materials"].as_array().unwrap();
    assert_eq!(mats.len(), 2);
    let names: Vec<&str> = mats.iter().map(|m| m["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["trunk", "leaves"]);
    let c = &mats[1]["pbrMetallicRoughness"]["baseColorFactor"];
    assert!((c[1].as_f64().unwrap() - 0.55).abs() < 1e-6);
    assert_eq!(doc["meshes"][0]["primitives"].as_array().unwrap().len(), 2);
    assert_eq!(doc["nodes"][0]["name"], "tree");
    // Same batch, same bytes (seeded noise is deterministic).
    let mut s2 = Session::new();
    let out2: Value = serde_json::from_str(&s2.apply_json(TREE)).unwrap();
    assert_eq!(out2["results"][6]["glb_base64"], ex["glb_base64"]);
}

#[test]
fn crate_cube_inset_flat_normals() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"crate","size":1}),
    );
    ok(
        &mut s,
        json!({"op":"select","object":"crate","select":{"all":true}}),
    );
    let r = ok(
        &mut s,
        json!({"op":"inset","object":"crate","thickness":0.08,"depth":-0.03,"individual":true}),
    );
    assert_eq!(r["counts"]["faces"], 6 + 24);
    assert_eq!(r["selection"]["count"], 6);
    let q = ok(
        &mut s,
        json!({"op":"query","object":"crate","include":["validate"]}),
    );
    assert_eq!(q["query"]["validate"]["valid"], true, "{q}");
    ok(
        &mut s,
        json!({"op":"set_material","object":"crate","name":"wood","color":[0.55,0.38,0.2]}),
    );
    ok(
        &mut s,
        json!({"op":"set_material","object":"crate","name":"panel","color":[0.4,0.27,0.14],"target":"selection"}),
    );
    let flat = ok(&mut s, json!({"op":"export_glb","normals":"flat"}));
    let smooth = ok(&mut s, json!({"op":"export_glb","normals":"smooth"}));
    let auto = ok(&mut s, json!({"op":"export_glb"}));
    // 30 quads, 4 corners each, nothing shared when flat.
    assert_eq!(flat["stats"]["vertices"], 120);
    assert_eq!(flat["stats"]["tris"], 60);
    // Smooth: one per vertex (32 after inset) plus UV seam splits; auto at
    // 30 degrees: the cube edges and recess walls are hard, so it is
    // between the two.
    let sv = smooth["stats"]["vertices"].as_u64().unwrap();
    let av = auto["stats"]["vertices"].as_u64().unwrap();
    assert!((32..120).contains(&sv), "{sv}");
    assert!(av > sv && av <= 120, "{av}");
    let (_, doc) = glb_json(&flat);
    assert_eq!(doc["materials"].as_array().unwrap().len(), 2);
}

#[test]
fn rock_from_sphere_and_displace() {
    let mut s = Session::new();
    let r = ok(
        &mut s,
        json!([
            {"op":"create_primitive","kind":"uv_sphere","name":"rock","radius":0.5,"segments":24,"rings":12},
            {"op":"displace","object":"rock","noise":{"seed":3,"amplitude":0.12,"frequency":2,"octaves":3}},
            {"op":"transform","object":"rock","target":"object","scale":[1,0.6,1]},
            {"op":"set_material","object":"rock","color":[0.45,0.43,0.4],"roughness":1},
            {"op":"export_glb","normals":"auto","angle_deg":40}
        ]),
    );
    let _ = r;
    let out = run(
        &mut s,
        json!({"op":"query","object":"rock","include":["bbox","validate"]}),
    );
    let q = &out["result"]["query"];
    assert_eq!(q["validate"]["valid"], true);
    let size = &q["bbox"]["size"];
    assert!(size[0].as_f64().unwrap() > 0.8 && size[0].as_f64().unwrap() < 1.3);
    assert!(size[1].as_f64().unwrap() < size[0].as_f64().unwrap());
    // Seeds differ -> shapes differ; same seed -> same shape.
    let pos = |seed: u32| {
        let mut s = Session::new();
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"uv_sphere","name":"r"}),
        );
        ok(
            &mut s,
            json!({"op":"displace","object":"r","noise":{"seed":seed,"amplitude":0.1,"frequency":3}}),
        );
        s.object("r").unwrap().mesh.positions().to_vec()
    };
    assert_eq!(pos(1), pos(1));
    assert_ne!(pos(1), pos(2));
}

#[test]
fn budget_rejects_before_allocating() {
    let mut s = Session::new();
    let t = std::time::Instant::now();
    let e = err(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","segments":4096,"rings":4096}),
    );
    assert!(t.elapsed().as_millis() < 200, "{:?}", t.elapsed());
    assert_eq!(e["code"], "budget_exceeded");
    assert_eq!(e["estimated_faces"], 16_777_216u64);
    assert_eq!(e["limit"], 200_000);
    assert_eq!(e["hint"], "lower segments/rings");
    assert_eq!(e["field"], "segments");
    assert!(s.objects().is_empty());
    assert_eq!(s.history().undo, 0);

    // Raising the limit lets it through the budget (the hard 4096 cap stays).
    let r = ok(&mut s, json!({"op":"set_limits","max_faces":1000}));
    assert_eq!(r["limits"]["max_faces"], 1000);
    let e = err(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","nx":40,"ny":40}),
    );
    assert_eq!(
        (e["code"].as_str(), e["hint"].as_str()),
        (Some("budget_exceeded"), Some("lower nx/ny"))
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c"}),
    );
    // 6 -> 24 -> 96 -> 384 -> 1536 faces.
    let e = err(&mut s, json!({"op":"subdivide","object":"c","levels":4}));
    assert_eq!(e["estimated_faces"], 1536);
    assert_eq!(e["field"], "levels");
    ok(&mut s, json!({"op":"subdivide","object":"c","levels":3}));
    assert_eq!(s.object("c").unwrap().mesh.num_faces(), 384);
    // Ops that do not grow never fail, even over the limit.
    ok(&mut s, json!({"op":"set_limits","max_faces":100}));
    ok(
        &mut s,
        json!({"op":"transform","object":"c","target":"object","translate":[1,0,0]}),
    );
    let e = err(&mut s, json!({"op":"mirror","object":"c","axis":"x"}));
    assert_eq!(e["code"], "budget_exceeded");
    let e = err(&mut s, json!({"op":"duplicate","object":"c"}));
    assert_eq!(e["code"], "budget_exceeded");
    assert_eq!(
        err(&mut s, json!({"op":"set_limits","max_faces":0}))["field"],
        "max_faces"
    );
    assert_eq!(
        ok(&mut s, json!({"op":"set_limits"}))["limits"]["max_faces"],
        100
    );

    // Overflow-proof predictions.
    let mut s = Session::new();
    let e = err(
        &mut s,
        json!({"op":"create_primitive","kind":"torus","segments":4294967295u32,"rings":4294967295u32}),
    );
    assert_eq!(e["code"], "budget_exceeded");
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c"}),
    );
    // Out-of-range levels report the valid range rather than a budget.
    let e = err(
        &mut s,
        json!({"op":"subdivide","object":"c","levels":4294967295u32}),
    );
    assert_eq!(
        (e["code"].as_str(), e["field"].as_str()),
        (Some("invalid_argument"), Some("levels"))
    );
    assert_eq!(e["valid_range"], "1..=4");
    // Session API used by the CLI.
    s.set_max_faces(10);
    assert_eq!(s.max_faces(), 10);
    let cmd: meshforge::command::Command = serde_json::from_value(
        json!({"op":"create_primitive","kind":"torus","segments":8,"rings":4}),
    )
    .unwrap();
    assert_eq!(s.predict_faces(&cmd), Some(32));
}

#[test]
fn import_is_checked_from_the_header() {
    let mut s = Session::new();
    let r = ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","segments":64,"rings":32}),
    );
    let _ = r;
    ok(
        &mut s,
        json!({"op":"set_material","object":"ball","color":[1,0,0]}),
    );
    let ex = ok(&mut s, json!({"op":"export_glb"}));
    let data = ex["glb_base64"].as_str().unwrap().to_string();
    let mut t = Session::new();
    t.set_max_faces(1000);
    let e = err(&mut t, json!({"op":"import_gltf","data":data}));
    assert_eq!(e["code"], "budget_exceeded");
    assert_eq!(e["estimated_faces"], 64 * 2 + 64 * 30 * 2);
    t.set_max_faces(100_000);
    ok(
        &mut t,
        json!({"op":"import_gltf","data":data,"name":"ball"}),
    );
    // The file's material came along with its colour.
    let m = &t.materials()[0];
    assert_eq!(m.name, "ball");
    assert_eq!(m.color, [1.0, 0.0, 0.0, 1.0]);
    // OBJ: counts face lines.
    let obj = "v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nf 1 2 3 4\n";
    let b64 = {
        // tiny base64 encoder for the test
        const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let b = obj.as_bytes();
        let mut o = String::new();
        for c in b.chunks(3) {
            let n = (c[0] as u32) << 16
                | (*c.get(1).unwrap_or(&0) as u32) << 8
                | *c.get(2).unwrap_or(&0) as u32;
            for i in 0..4 {
                if i <= c.len() {
                    o.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
                } else {
                    o.push('=');
                }
            }
        }
        o
    };
    t.set_max_faces(1);
    ok(&mut t, json!({"op":"import_obj","data":b64,"name":"quad"}));
}

#[test]
fn degenerate_geometry_and_noop_warnings() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"box"}),
    );
    // Zero scale.
    let e = err(
        &mut s,
        json!({"op":"transform","object":"box","target":"object","scale":[1,0,1]}),
    );
    assert_eq!(e["code"], "invalid_argument");
    assert_eq!(e["field"], "scale");
    assert!(e["valid_range"].as_str().unwrap().contains("non-zero"));
    assert!(e["hint"].as_str().is_some());
    let e = err(
        &mut s,
        json!({"op":"transform","object":"box","target":"object","scale":0}),
    );
    assert_eq!(e["field"], "scale");
    // Extrude the whole closed cube: nothing to do.
    ok(
        &mut s,
        json!({"op":"select","object":"box","select":{"all":true}}),
    );
    let undo = s.history().undo;
    let r = ok(
        &mut s,
        json!({"op":"extrude","object":"box","distance":0.2}),
    );
    assert_eq!(
        r["warnings"],
        json!(["extrude: selection covers the whole closed surface; nothing to extrude. Did you mean inset or scale?"])
    );
    assert_eq!(r["counts"]["faces"], 6);
    assert_eq!(s.history().undo, undo);
    // Selection that matches nothing.
    let r = ok(
        &mut s,
        json!({"op":"select","object":"box","select":{"in_box":{"min":[5,5,5],"max":[6,6,6]}}}),
    );
    assert!(r["warnings"][0]
        .as_str()
        .unwrap()
        .starts_with("select: matched nothing"));
    // Merge that removes nothing.
    let r = ok(
        &mut s,
        json!({"op":"merge_by_distance","object":"box","distance":0.0001}),
    );
    assert!(r["warnings"][0]
        .as_str()
        .unwrap()
        .contains("nothing merged"));
    // Zero distance extrude warns (the caps are meant to move next).
    let r = ok(
        &mut s,
        json!({"op":"extrude","object":"box","faces":[3],"distance":0}),
    );
    assert!(r["warnings"][0].as_str().unwrap().contains("distance is 0"));
    // ... and validate now flags the zero-area side faces.
    let q = ok(
        &mut s,
        json!({"op":"query","object":"box","include":["validate"]}),
    );
    let v = &q["query"]["validate"];
    assert_eq!(v["valid"], false);
    assert_eq!(v["zero_area_faces"], 4);
    assert_eq!(v["zero_area_face_ids"].as_array().unwrap().len(), 4);
    assert_eq!(v["degenerate_edges"], 4);
    ok(&mut s, json!({"op":"undo"}));
    // Identity transform, zero displacement.
    let r = ok(
        &mut s,
        json!({"op":"transform","object":"box","target":"object","translate":[0,0,0]}),
    );
    assert!(r["warnings"][0].as_str().unwrap().contains("identity"));
    let r = ok(
        &mut s,
        json!({"op":"displace","object":"box","noise":{"amplitude":0}}),
    );
    assert!(r["warnings"][0].as_str().unwrap().contains("nothing moved"));
    // Inset that would fold the face.
    let e = err(
        &mut s,
        json!({"op":"inset","object":"box","faces":[3],"thickness":0.7}),
    );
    assert_eq!(e["field"], "thickness");
    assert!(e["valid_range"].as_str().unwrap().contains("0.5"));
    let e = err(
        &mut s,
        json!({"op":"inset","object":"box","faces":[3],"thickness":0}),
    );
    assert_eq!(e["field"], "thickness");
    assert_eq!(s.object("box").unwrap().mesh.num_faces(), 6);
    // Unknown fields are still rejected.
    let e = err(
        &mut s,
        json!({"op":"inset","object":"box","faces":[3],"thicknes":0.1}),
    );
    assert_eq!(e["code"], "parse");
}

#[test]
fn new_primitives_duplicate_join_and_undo() {
    let mut s = Session::new();
    for (kind, faces) in [("cone", 17), ("torus", 24 * 12), ("capsule", 16 * 9)] {
        let r = ok(
            &mut s,
            json!({"op":"create_primitive","kind":kind,"name":kind}),
        );
        assert_eq!(r["counts"]["faces"], faces, "{kind}");
        let q = ok(
            &mut s,
            json!({"op":"query","object":kind,"include":["validate"]}),
        );
        assert_eq!(q["query"]["validate"]["valid"], true);
    }
    let e = err(
        &mut s,
        json!({"op":"create_primitive","kind":"torus","radius":0.5,"minor_radius":0.6}),
    );
    assert_eq!(e["field"], "minor_radius");
    let e = err(
        &mut s,
        json!({"op":"create_primitive","kind":"capsule","radius":0.5,"height":0.5}),
    );
    assert_eq!(e["field"], "height");
    let e = err(
        &mut s,
        json!({"op":"create_primitive","kind":"cone","rings":3}),
    );
    assert_eq!(e["field"], "rings");

    let r = ok(
        &mut s,
        json!({"op":"duplicate","object":"cone","translate":[2,0,0]}),
    );
    assert_eq!(r["created_objects"], json!(["cone.1"]));
    let bb = &r["stats"]["bbox"]["center"];
    assert!((bb[0].as_f64().unwrap() - 2.0).abs() < 1e-5);
    ok(
        &mut s,
        json!({"op":"set_material","object":"cone","name":"red","color":[1,0,0,1]}),
    );
    ok(
        &mut s,
        json!({"op":"set_material","object":"cone.1","name":"blue","color":[0,0,1]}),
    );
    let before = s.objects().len();
    let r = ok(
        &mut s,
        json!({"op":"join","objects":["cone","cone.1"],"name":"pair","keep_sources":true}),
    );
    assert_eq!(r["counts"]["faces"], 34);
    assert_eq!(s.objects().len(), before + 1);
    let mat = s
        .object("pair")
        .unwrap()
        .mesh
        .attr(meshforge::AttrDomain::Face, "material")
        .unwrap()
        .as_i32()
        .unwrap()
        .to_vec();
    assert_eq!(&mat[..17], &[0; 17]);
    assert_eq!(&mat[17..34], &[1; 17]);
    // Updating a material by name recolours every user.
    let r = ok(
        &mut s,
        json!({"op":"set_material","object":"torus","name":"red","color":[0.9,0.1,0.1]}),
    );
    assert_eq!(r["material"]["index"], 0);
    assert_eq!(s.materials().len(), 2);
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(s.materials()[0].color, [1.0, 0.0, 0.0, 1.0]);
    // Join removing sources, then undo brings them back.
    ok(&mut s, json!({"op":"join","objects":["torus","capsule"]}));
    assert!(s.object("capsule").is_none());
    assert_eq!(
        s.object("torus").unwrap().mesh.num_faces(),
        24 * 12 + 16 * 9
    );
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(s.object("capsule").unwrap().mesh.num_faces(), 16 * 9);
    assert_eq!(s.object("torus").unwrap().mesh.num_faces(), 24 * 12);
    let e = err(&mut s, json!({"op":"join","objects":["torus"]}));
    assert_eq!(e["field"], "objects");
    let e = err(
        &mut s,
        json!({"op":"join","objects":["torus","capsule"],"name":"cone"}),
    );
    assert_eq!(e["code"], "object_exists");
    // Materials survive later edits.
    ok(&mut s, json!({"op":"subdivide","object":"pair"}));
    let mat = s
        .object("pair")
        .unwrap()
        .mesh
        .attr(meshforge::AttrDomain::Face, "material")
        .unwrap()
        .as_i32()
        .unwrap()
        .to_vec();
    assert!(mat.contains(&0) && mat.contains(&1) && !mat.contains(&-1));
}
