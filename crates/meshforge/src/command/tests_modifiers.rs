//! Command tests for bevel, array, solidify and the modifier stack.

use super::*;
use crate::modifiers::Modifier;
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
    let out = run(s, cmd.clone());
    assert_eq!(out["ok"], false, "command {cmd} should fail: {out}");
    out["error"].clone()
}

fn cube(s: &mut Session, name: &str) {
    ok(
        s,
        json!({"op":"create_primitive","kind":"cube","name":name}),
    );
}

fn faces(r: &Value) -> u64 {
    r["counts"]["faces"].as_u64().unwrap()
}

fn warnings(r: &Value) -> String {
    r["warnings"].to_string()
}

#[test]
fn bevel_targets() {
    let mut s = Session::new();
    cube(&mut s, "a");
    let r = ok(
        &mut s,
        json!({"op":"bevel","object":"a","select":{"sharper_than_deg":30},"width":0.05,"segments":3}),
    );
    assert_eq!(faces(&r), 98);
    assert_eq!(r["selection"]["count"], 92);
    assert_eq!(r["deleted_vertices"].as_array().unwrap().len(), 8);
    s.object("a").unwrap().mesh.validate().unwrap();
    // One edge by vertex ids.
    cube(&mut s, "b");
    let r = ok(
        &mut s,
        json!({"op":"bevel","object":"b","edges":[[0,2]],"width":0.1,"segments":2}),
    );
    assert_eq!(r["counts"], json!({"vertices":12,"edges":18,"faces":8}));
    // A face's outline (the top face of a cube: 4 border edges).
    cube(&mut s, "c");
    let r = ok(
        &mut s,
        json!({"op":"bevel","object":"c","faces":[3],"width":0.1}),
    );
    // 4 strips; at each corner the two strips meet on the vertical edge.
    assert_eq!(faces(&r), 6 + 4);
    // From a face selection, same result.
    cube(&mut s, "d");
    ok(
        &mut s,
        json!({"op":"select","object":"d","select":{"faces":[3]}}),
    );
    let r = ok(&mut s, json!({"op":"bevel","object":"d","width":0.1}));
    assert_eq!(faces(&r), 10);
    // Vertices.
    cube(&mut s, "e");
    let r = ok(
        &mut s,
        json!({"op":"bevel","object":"e","vertices":[0,1],"affect":"vertices","width":0.2}),
    );
    assert_eq!(faces(&r), 8);
    // Edges between given vertices.
    cube(&mut s, "f");
    let r = ok(
        &mut s,
        json!({"op":"bevel","object":"f","vertices":[0,2],"width":0.1}),
    );
    assert_eq!(faces(&r), 7);
    // All edges, percent width, harden normals keeps stored normals.
    cube(&mut s, "g");
    ok(
        &mut s,
        json!({"op":"bevel","object":"g","select":{"all":true},"width":10,"width_mode":"percent","harden_normals":true}),
    );
    assert!(s
        .object("g")
        .unwrap()
        .mesh
        .attr(AttrDomain::Corner, NORMAL)
        .is_some());
    // Undo restores the cube.
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(s.object("g").unwrap().mesh.num_faces(), 6);
}

#[test]
fn bevel_noops_warn_and_errors_keep_format() {
    let mut s = Session::new();
    cube(&mut s, "a");
    let before = s.history().undo;
    let r = ok(
        &mut s,
        json!({"op":"bevel","object":"a","select":{"all":true},"width":0}),
    );
    assert!(warnings(&r).contains("width is 0"), "{r}");
    assert_eq!(faces(&r), 6);
    let r = ok(&mut s, json!({"op":"bevel","object":"a","width":0.1}));
    assert!(warnings(&r).contains("nothing is selected"), "{r}");
    let r = ok(
        &mut s,
        json!({"op":"bevel","object":"a","select":{"sharper_than_deg":120},"width":0.1}),
    );
    assert!(warnings(&r).contains("sharper than 120"), "{r}");
    let r = ok(
        &mut s,
        json!({"op":"bevel","object":"a","edges":[],"width":0.1}),
    );
    assert!(warnings(&r).contains("edges is empty"), "{r}");
    let r = ok(
        &mut s,
        json!({"op":"bevel","object":"a","faces":[0,1,2,3,4,5],"width":0.1}),
    );
    assert!(warnings(&r).contains("no border edges"), "{r}");
    // No-ops are not recorded.
    assert_eq!(s.history().undo, before);
    // Open boundary edges are skipped.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":2,"ny":1}),
    );
    let r = ok(
        &mut s,
        json!({"op":"bevel","object":"g","edges":[[0,1]],"width":0.1}),
    );
    assert!(warnings(&r).contains("boundary"), "{r}");
    let r = ok(
        &mut s,
        json!({"op":"bevel","object":"g","select":{"all":true},"width":0.1}),
    );
    assert!(warnings(&r).contains("skipped"), "{r}");
    // Clamping warns.
    cube(&mut s, "c");
    let r = ok(
        &mut s,
        json!({"op":"bevel","object":"c","select":{"all":true},"width":5}),
    );
    assert!(warnings(&r).contains("clamped"), "{r}");
    // Errors.
    let e = err(
        &mut s,
        json!({"op":"bevel","object":"a","edges":[[0,7]],"width":0.1}),
    );
    assert_eq!(e["code"], "edge_not_found");
    let e = err(
        &mut s,
        json!({"op":"bevel","object":"a","select":{"all":true},"width":-1}),
    );
    assert_eq!(
        (e["code"].as_str(), e["field"].as_str()),
        (Some("invalid_argument"), Some("width"))
    );
    let e = err(
        &mut s,
        json!({"op":"bevel","object":"a","select":{"all":true},"width":0.1,"segments":0}),
    );
    assert_eq!(e["field"], "segments");
    let e = err(
        &mut s,
        json!({"op":"bevel","object":"a","select":{"all":true},"width":0.1,"profile":1}),
    );
    assert_eq!(e["field"], "profile");
    let e = err(
        &mut s,
        json!({"op":"bevel","object":"a","faces":[3],"edges":[[0,2]],"width":0.1}),
    );
    assert_eq!(e["code"], "invalid_argument");
    let e = err(
        &mut s,
        json!({"op":"bevel","object":"a","select":{},"width":0.1}),
    );
    assert_eq!(e["field"], "select");
    let e = err(
        &mut s,
        json!({"op":"bevel","object":"a","width":0.1,"segs":2}),
    );
    assert_eq!(e["code"], "parse");
    let e = err(
        &mut s,
        json!({"op":"bevel","object":"a","faces":[99],"width":0.1}),
    );
    assert_eq!(e["code"], "face_not_found");
}

#[test]
fn array_grid_and_upright() {
    let mut s = Session::new();
    cube(&mut s, "tile");
    let r = ok(
        &mut s,
        json!({"op":"array","object":"tile","count":4,"offset":[1.5,0,0],"count2":3,"offset2":[0,0,1.5],"count3":2,"offset3":[0,1.5,0]}),
    );
    assert_eq!(faces(&r), 6 * 24);
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"leg","radius":0.04,"height":0.6,"center":[0.25,0,0]}),
    );
    let r = ok(
        &mut s,
        json!({"op":"array","object":"leg","count":4,"axis":"y","rotate_copies":false}),
    );
    assert_eq!(faces(&r), 4 * 18);
    // Upright copies: every leg is still a vertical cylinder of radius 0.04.
    let bb = mesh_bb(&s, "leg");
    assert!(
        (bb.max[0] - 0.29).abs() < 1e-4 && (bb.min[0] + 0.29).abs() < 1e-4,
        "{bb:?}"
    );
    let e = err(
        &mut s,
        json!({"op":"array","object":"leg","count":2,"offset":[1,0,0],"rotate_copies":false}),
    );
    assert_eq!(e["field"], "rotate_copies");
    assert!(e["message"].as_str().unwrap().contains("give axis"), "{e}");
    let e = err(
        &mut s,
        json!({"op":"array","object":"tile","count":2,"count2":3}),
    );
    assert_eq!(e["field"], "offset2");
    let e = err(
        &mut s,
        json!({"op":"array","object":"tile","count":2,"offset3":[0,1,0]}),
    );
    assert_eq!(e["field"], "count3");
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c"}),
    );
    let e = err(
        &mut s,
        json!({"op":"array","object":"c","count":200,"count2":100,"offset2":[0,1,0]}),
    );
    assert_eq!(e["field"], "count2");
    assert!(e["message"].as_str().unwrap().contains("20000"), "{e}");
    // Modifier form evaluates the same grid.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"m"}),
    );
    let r = ok(
        &mut s,
        json!({"op":"add_modifier","object":"m","modifier":{"type":"array","count":2,"offset":[2,0,0],"count2":2,"offset2":[0,2,0]}}),
    );
    assert_eq!(r["modifiers"]["evaluated"]["faces"], 24, "{r}");
}

fn mesh_bb(s: &Session, name: &str) -> crate::Aabb {
    s.object(name).unwrap().mesh.bounding_box().unwrap()
}

#[test]
fn array_and_solidify_commands() {
    let mut s = Session::new();
    cube(&mut s, "a");
    let r = ok(
        &mut s,
        json!({"op":"array","object":"a","count":3,"offset":[2,0,0]}),
    );
    assert_eq!(faces(&r), 18);
    assert_eq!(r["selection"]["count"], 12);
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"t","size":0.2,"center":[1,0,0]}),
    );
    let r = ok(
        &mut s,
        json!({"op":"array","object":"t","count":12,"axis":"y"}),
    );
    assert_eq!(faces(&r), 72);
    let r = ok(
        &mut s,
        json!({"op":"array","object":"t","count":2,"axis":[0,0,1],"angle_deg":90,"center":[0,0,0]}),
    );
    assert_eq!(faces(&r), 144);
    let r = ok(&mut s, json!({"op":"array","object":"a","count":1}));
    assert!(warnings(&r).contains("count is 1"));
    let e = err(
        &mut s,
        json!({"op":"array","object":"a","count":2,"offset":[1,0,0],"axis":"x"}),
    );
    assert_eq!(e["field"], "offset");
    let e = err(&mut s, json!({"op":"array","object":"a","count":0}));
    assert_eq!(e["field"], "count");
    let e = err(
        &mut s,
        json!({"op":"array","object":"a","count":2,"angle_deg":90}),
    );
    assert_eq!(e["field"], "angle_deg");
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"big","nx":50,"ny":50}),
    );
    let e = err(&mut s, json!({"op":"array","object":"big","count":10000}));
    assert!(e["message"].as_str().unwrap().contains("faces"), "{e}");
    // Welded tiles.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g"}),
    );
    let r = ok(
        &mut s,
        json!({"op":"array","object":"g","count":4,"offset":[1,0,0],"merge_distance":0.001}),
    );
    assert_eq!(r["counts"], json!({"vertices":10,"edges":13,"faces":4}));
    assert_eq!(r["renumbered"], true);
    let r = ok(
        &mut s,
        json!({"op":"solidify","object":"g","thickness":0.1}),
    );
    assert_eq!(faces(&r), 4 * 2 + 10);
    s.object("g").unwrap().mesh.validate().unwrap();
    let r = ok(&mut s, json!({"op":"solidify","object":"g","thickness":0}));
    assert!(warnings(&r).contains("thickness is 0"));
    let e = err(
        &mut s,
        json!({"op":"solidify","object":"g","thickness":0.1,"offset":3}),
    );
    assert_eq!(e["field"], "offset");
}

#[test]
fn modifier_stack_commands_and_undo() {
    let mut s = Session::new();
    cube(&mut s, "a");
    let r = ok(
        &mut s,
        json!({"op":"add_modifier","object":"a","modifier":{"type":"bevel","width":0.05,"segments":3,"angle_deg":30}}),
    );
    assert_eq!(r["modifiers"]["evaluated"]["faces"], 98);
    assert_eq!(faces(&r), 6, "the cage is unchanged");
    let r = ok(
        &mut s,
        json!({"op":"add_modifier","object":"a","modifier":{"type":"array","count":2,"offset":[3,0,0]}}),
    );
    assert_eq!(r["modifiers"]["evaluated"]["faces"], 196);
    assert_eq!(r["modifiers"]["stages"][1]["type"], "array");
    // Preview shows the evaluated mesh, the cage buffers the base.
    let p = s.preview_buffers("a", true).unwrap();
    let c = s.cage_preview_buffers("a", true).unwrap();
    assert_eq!(c.tri_faces.len(), 12);
    assert!(p.tri_faces.len() > 300);
    // Toggle, edit, move.
    let r = ok(
        &mut s,
        json!({"op":"set_modifier","object":"a","index":0,"enabled":false}),
    );
    assert_eq!(r["modifiers"]["evaluated"]["faces"], 12);
    let r = ok(
        &mut s,
        json!({"op":"set_modifier","object":"a","index":0,"modifier":{"type":"bevel","width":0.05,"segments":1,"angle_deg":30}}),
    );
    assert_eq!(r["modifiers"]["evaluated"]["faces"], 52);
    let r = ok(
        &mut s,
        json!({"op":"move_modifier","object":"a","from":1,"to":0}),
    );
    assert_eq!(r["modifiers"]["stack"][0]["type"], "array");
    assert_eq!(r["modifiers"]["evaluated"]["faces"], 52);
    // Editing the cage re-evaluates.
    ok(
        &mut s,
        json!({"op":"extrude","object":"a","faces":[3],"distance":0.5}),
    );
    let q = ok(
        &mut s,
        json!({"op":"query","object":"a","include":["modifiers"]}),
    );
    let ev = q["query"]["modifiers"]["evaluated"]["faces"]
        .as_u64()
        .unwrap();
    assert!(ev > 52, "{q}");
    // Save and restore the stack.
    let saved = q["query"]["modifiers"]["stack"].clone();
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"a","modifiers":[]}),
    );
    assert!(s.object("a").unwrap().modifiers.is_empty());
    let r = ok(
        &mut s,
        json!({"op":"set_modifiers","object":"a","modifiers":saved}),
    );
    assert_eq!(r["modifiers"]["evaluated"]["faces"].as_u64().unwrap(), ev);
    // Undo walks back through set_modifiers, extrude, move, set, set.
    for _ in 0..2 {
        ok(&mut s, json!({"op":"undo"}));
    }
    assert_eq!(s.object("a").unwrap().modifiers.len(), 2);
    ok(&mut s, json!({"op":"undo","steps":4}));
    let o = s.object("a").unwrap();
    assert_eq!(o.mesh.num_faces(), 6);
    assert_eq!(o.modifiers.entries()[0].kind.type_name(), "bevel");
    assert!(o.modifiers.entries()[0].enabled);
    assert_eq!(o.evaluated().num_faces(), 196);
    ok(&mut s, json!({"op":"redo","steps":6}));
    assert_eq!(s.object("a").unwrap().evaluated().num_faces() as u64, ev);
    // Remove and errors.
    let e = err(
        &mut s,
        json!({"op":"remove_modifier","object":"a","index":5}),
    );
    assert_eq!(e["field"], "index");
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"a","modifier":{"type":"bevel","width":-1}}),
    );
    assert_eq!(e["field"], "modifier.width");
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"a","modifier":{"type":"twist"}}),
    );
    assert_eq!(e["code"], "parse");
    let e = err(
        &mut s,
        json!({"op":"set_modifiers","object":"a","modifiers":[{"type":"merge","distance":0}]}),
    );
    assert_eq!(e["field"], "modifiers[0].modifier.distance");
    ok(
        &mut s,
        json!({"op":"remove_modifier","object":"a","index":1}),
    );
    assert_eq!(s.object("a").unwrap().modifiers.len(), 1);
}

#[test]
fn apply_and_export() {
    let mut s = Session::new();
    cube(&mut s, "a");
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"a","modifier":{"type":"array","count":2,"offset":[3,0,0]}}),
    );
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"a","modifier":{"type":"bevel","width":0.05,"angle_deg":30}}),
    );
    // Export applies modifiers by default.
    let full = ok(&mut s, json!({"op":"export_glb"}))["glb_bytes"]
        .as_u64()
        .unwrap();
    let cage = ok(&mut s, json!({"op":"export_glb","apply_modifiers":false}))["glb_bytes"]
        .as_u64()
        .unwrap();
    assert!(full > cage);
    // Apply the second one alone: warns that the first is not baked.
    let r = ok(
        &mut s,
        json!({"op":"apply_modifier","object":"a","index":1}),
    );
    assert!(warnings(&r).contains("not baked"), "{r}");
    assert_eq!(faces(&r), 26);
    assert_eq!(r["modifiers"]["evaluated"]["faces"], 52);
    let r = ok(
        &mut s,
        json!({"op":"apply_modifier","object":"a","all":true}),
    );
    assert_eq!(faces(&r), 52);
    assert_eq!(r["renumbered"], true);
    assert!(s.object("a").unwrap().modifiers.is_empty());
    let e = err(&mut s, json!({"op":"apply_modifier","object":"a"}));
    assert_eq!(e["code"], "invalid_argument");
    ok(&mut s, json!({"op":"undo","steps":2}));
    let o = s.object("a").unwrap();
    assert_eq!((o.mesh.num_faces(), o.modifiers.len()), (6, 2));
    // A failing stage is reported and skipped.
    cube(&mut s, "b");
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"b","modifier":{"type":"subdivide","levels":1}}),
    );
    let r = ok(
        &mut s,
        json!({"op":"query","object":"b","include":["modifiers","counts"]}),
    );
    assert_eq!(r["query"]["modifiers"]["evaluated"]["faces"], 24);
}

#[test]
fn materials_survive_bevel_array_and_modifiers() {
    use crate::attr::MATERIAL;
    let mut s = Session::new();
    cube(&mut s, "a");
    ok(
        &mut s,
        json!({"op":"set_material","object":"a","name":"grey"}),
    );
    ok(
        &mut s,
        json!({"op":"set_material","object":"a","name":"red","color":[1,0,0],"faces":[3]}),
    );
    let mat = |s: &Session, m: &Mesh, f: u32| -> i32 {
        let _ = s;
        m.attr(AttrDomain::Face, MATERIAL)
            .unwrap()
            .as_i32()
            .unwrap()[f as usize]
    };
    let red = mat(&s, &s.object("a").unwrap().mesh, 3);
    let grey = mat(&s, &s.object("a").unwrap().mesh, 0);
    assert_ne!(red, grey);
    let r = ok(
        &mut s,
        json!({"op":"bevel","object":"a","select":{"all":true},"width":0.1,"segments":2}),
    );
    let m = &s.object("a").unwrap().mesh;
    assert_eq!(mat(&s, m, 3), red);
    // New faces take a material of an adjacent original face.
    for f in ids(&r["new_faces"]) {
        let v = mat(&s, m, f);
        assert!(v == red || v == grey);
    }
    let nf = m.face_slots() as u32;
    ok(
        &mut s,
        json!({"op":"array","object":"a","count":2,"offset":[3,0,0]}),
    );
    let m = &s.object("a").unwrap().mesh;
    assert_eq!(
        mat(&s, m, nf + 3),
        red,
        "copy of the top face keeps its material"
    );
    ok(
        &mut s,
        json!({"op":"solidify","object":"a","thickness":0.02}),
    );
    // Evaluated modifiers keep it too.
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"a","modifier":{"type":"bevel","width":0.01,"angle_deg":30}}),
    );
    let ev = s.object("a").unwrap().evaluated();
    let l = ev
        .attr(AttrDomain::Face, MATERIAL)
        .unwrap()
        .as_i32()
        .unwrap();
    assert_eq!(l[3], red);
}

fn ids(v: &Value) -> Vec<u32> {
    v.as_array()
        .map(|a| a.iter().map(|x| x.as_u64().unwrap() as u32).collect())
        .unwrap_or_default()
}

#[test]
fn face_budget_covers_new_ops() {
    let mut s = Session::new();
    cube(&mut s, "a");
    ok(&mut s, json!({"op":"set_limits","max_faces":500}));
    let e = err(
        &mut s,
        json!({"op":"bevel","object":"a","select":{"all":true},"width":0.1,"segments":10}),
    );
    assert_eq!(
        (e["code"].as_str(), e["field"].as_str()),
        (Some("budget_exceeded"), Some("segments"))
    );
    let e = err(&mut s, json!({"op":"array","object":"a","count":100}));
    assert_eq!(e["field"], "count");
    let e = err(
        &mut s,
        json!({"op":"add_modifier","object":"a","modifier":{"type":"subdivide","levels":4}}),
    );
    assert_eq!(e["code"], "budget_exceeded");
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"a","modifier":{"type":"array","count":10}}),
    );
    let e = err(
        &mut s,
        json!({"op":"set_modifier","object":"a","index":0,"modifier":{"type":"array","count":1000}}),
    );
    assert_eq!(e["code"], "budget_exceeded");
    assert_eq!(
        s.predict_faces(
            &serde_json::from_value(json!({"op":"array","object":"a","count":3})).unwrap()
        ),
        Some(18)
    );
}

#[test]
fn stl_import_export_commands() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"rod","segments":12}),
    );
    let r = ok(
        &mut s,
        json!({"op":"export_stl","objects":["rod"],"z_up":true,"path":"rod.stl"}),
    );
    // 12 side quads + two 12-gons = 24 + 20 triangles.
    assert_eq!(r["stats"]["tris"], 44);
    assert_eq!(r["stl_bytes"], 84 + 50 * 44);
    assert_eq!(r["path"], "rod.stl");
    let data = r["stl_base64"].as_str().unwrap().to_string();
    let r = ok(
        &mut s,
        json!({"op":"import_stl","data":data,"name":"back","z_up":true}),
    );
    assert_eq!(r["import"]["format"], "binary");
    assert_eq!(r["import"]["watertight"], true, "{r}");
    assert_eq!(r["counts"]["vertices"], 24);
    assert_eq!(r["counts"]["faces"], 44);
    assert!(r.get("warnings").is_none(), "{r}");
    let (a, b) = (mesh_bb(&s, "rod"), mesh_bb(&s, "back"));
    for k in 0..3 {
        assert!((a.min[k] - b.min[k]).abs() < 1e-6 && (a.max[k] - b.max[k]).abs() < 1e-6);
    }
    // A watertight import works with booleans.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"block","size":0.8}),
    );
    #[cfg(feature = "boolean")]
    ok(
        &mut s,
        json!({"op":"boolean","object":"block","with":"back","mode":"difference"}),
    );
    // Open input is imported and reported.
    let tri = "c29saWQgdApmYWNldCBub3JtYWwgMCAwIDEKb3V0ZXIgbG9vcAp2ZXJ0ZXggMCAwIDAKdmVydGV4IDEgMCAwCnZlcnRleCAwIDEgMAplbmRsb29wCmVuZGZhY2V0CmVuZHNvbGlkIHQK";
    let r = ok(&mut s, json!({"op":"import_stl","data":tri}));
    assert_eq!(r["object"], "stl");
    assert_eq!(r["import"]["boundary_edges"], 3);
    assert_eq!(r["import"]["watertight"], false);
    assert!(warnings(&r).contains("not watertight"), "{r}");
    // Errors say what to fix.
    let e = err(&mut s, json!({"op":"import_stl","data":"AAAA"}));
    assert_eq!(e["code"], "import");
    assert!(e["message"].as_str().unwrap().contains("bytes"), "{e}");
    let e = err(
        &mut s,
        json!({"op":"import_stl","data":tri,"weld_distance":-1}),
    );
    assert_eq!(e["field"], "weld_distance");
    let e = err(&mut s, json!({"op":"export_stl","objects":["nope"]}));
    assert_eq!(e["code"], "unknown_object", "{e}");
    // Budget: a file over max_faces is refused before decoding.
    ok(&mut s, json!({"op":"set_limits","max_faces":10}));
    let e = err(&mut s, json!({"op":"import_stl","data":data}));
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    // Undo removes the import.
    ok(&mut s, json!({"op":"set_limits","max_faces":200000}));
    ok(&mut s, json!({"op":"undo"}));
}

#[test]
fn helix_and_thread_commands() {
    let mut s = Session::new();
    let r = ok(
        &mut s,
        json!({"op":"helix","name":"spring","radius":0.3,"pitch":0.15,"turns":6,"tube_radius":0.03}),
    );
    // 6 turns x 32 segments x 8 around + 2 caps.
    assert_eq!(faces(&r), 6 * 32 * 8 + 2);
    assert!(r["path_length"].as_f64().unwrap() > 11.0);
    let q = ok(
        &mut s,
        json!({"op":"query","object":"spring","include":["validate"]}),
    );
    assert_eq!(q["query"]["validate"]["valid"], true, "{q}");
    assert!(s.object("spring").unwrap().mesh.boundary_loops().is_empty());
    // Path only: points, no object.
    let r = ok(
        &mut s,
        json!({"op":"helix","radius":0.5,"pitch":0.2,"turns":2,"segments_per_turn":16,"output":"path","center":[0,1,0]}),
    );
    assert_eq!(r["points"].as_array().unwrap().len(), 33);
    assert_eq!(r["points"][0], json!([0.5, 1.0, 0.0]));
    assert!(r.get("created_objects").is_none());
    assert_eq!(s.objects().len(), 1);
    let e = err(
        &mut s,
        json!({"op":"helix","output":"path","tube_radius":0.1}),
    );
    assert_eq!(e["field"], "tube_radius");
    // Overlapping coils are refused with a fix.
    let e = err(&mut s, json!({"op":"helix","pitch":0.05}));
    assert_eq!(e["field"], "tube_radius");
    assert!(
        e["message"].as_str().unwrap().contains("raise pitch"),
        "{e}"
    );
    let e = err(&mut s, json!({"op":"helix","handedness":"sideways"}));
    assert_eq!(e["code"], "parse", "{e}");
    // Budget.
    let e = err(
        &mut s,
        json!({"op":"helix","turns":1000,"segments_per_turn":256,"tube_segments":64,"pitch":1}),
    );
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    // Thread: closed manifold bolt shaft; a boolean accepts it.
    let r = ok(
        &mut s,
        json!({"op":"thread","name":"bolt","radius":0.1,"length":0.6,"pitch":0.05}),
    );
    assert_eq!(faces(&r), 12 * 12 * 32 + 2);
    let bolt = &s.object("bolt").unwrap().mesh;
    bolt.validate().unwrap();
    assert!(bolt.boundary_loops().is_empty());
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"head","radius":0.18,"height":0.1,"segments":6,"center":[0,0.34,0]}),
    );
    #[cfg(feature = "boolean")]
    ok(
        &mut s,
        json!({"op":"boolean","object":"bolt","with":"head","mode":"union"}),
    );
    assert!(s.object("bolt").unwrap().mesh.boundary_loops().is_empty());
    // Tags: helix side / cap_start / cap_end, thread side / top / bottom.
    let r = ok(
        &mut s,
        json!({"op":"select","object":"spring","select":{"tag":"cap_end"}}),
    );
    assert_eq!(r["selection"]["count"], 1, "{r}");
    let r = ok(
        &mut s,
        json!({"op":"select","object":"spring","select":{"tag":"side"}}),
    );
    assert_eq!(r["selection"]["count"], 6 * 32 * 8);
    ok(
        &mut s,
        json!({"op":"thread","name":"rod","radius":0.1,"length":0.6,"pitch":0.05}),
    );
    for (tag, n) in [
        ("top", 1),
        ("bottom", 1),
        ("cap", 2),
        ("side", 12 * 12 * 32),
    ] {
        let r = ok(
            &mut s,
            json!({"op":"select","object":"rod","select":{"tag":tag}}),
        );
        assert_eq!(r["selection"]["count"], n, "{tag}: {r}");
    }
    let e = err(&mut s, json!({"op":"thread","radius":0.1,"depth":0.2}));
    assert_eq!(e["field"], "depth");
    assert!(
        e["message"].as_str().unwrap().contains("lower depth"),
        "{e}"
    );
}

/// Winding number of `q` against the object's surface (fan-triangulated
/// faces): about 1 inside the solid, 0 outside.
#[cfg(feature = "boolean")]
fn winding(s: &Session, name: &str, q: [f32; 3]) -> f64 {
    let m = &s.object(name).unwrap().mesh;
    let mut w = 0.0f64;
    for f in m.faces() {
        let v: Vec<[f64; 3]> = m
            .face_vertices(f)
            .map(|v| {
                let p = m.pos[v.index()];
                [0, 1, 2].map(|i| (p[i] - q[i]) as f64)
            })
            .collect();
        for i in 1..v.len() - 1 {
            let (a, b, c) = (v[0], v[i], v[i + 1]);
            let n = |x: [f64; 3]| (x[0] * x[0] + x[1] * x[1] + x[2] * x[2]).sqrt();
            let d = |x: [f64; 3], y: [f64; 3]| x[0] * y[0] + x[1] * y[1] + x[2] * y[2];
            let cr = [
                b[1] * c[2] - b[2] * c[1],
                b[2] * c[0] - b[0] * c[2],
                b[0] * c[1] - b[1] * c[0],
            ];
            let (la, lb, lc) = (n(a), n(b), n(c));
            let den = la * lb * lc + d(a, b) * lc + d(b, c) * la + d(c, a) * lb;
            w += 2.0 * d(a, cr).atan2(den);
        }
    }
    w / (4.0 * std::f64::consts::PI)
}

/// The agent benchmark's L bracket (ms_bracket start file: 12 vertices,
/// 20 triangles), as object `bracket`.
#[cfg(feature = "boolean")]
fn bench_bracket(s: &mut Session) {
    let p: Vec<[f32; 3]> = vec![
        [-40.0, 0.0, -30.0],
        [-40.0, 0.0, 30.0],
        [-40.0, 60.0, 30.0],
        [-40.0, 60.0, 22.0],
        [-40.0, 8.0, 22.0],
        [-40.0, 8.0, -30.0],
        [40.0, 0.0, -30.0],
        [40.0, 0.0, 30.0],
        [40.0, 60.0, 30.0],
        [40.0, 60.0, 22.0],
        [40.0, 8.0, 22.0],
        [40.0, 8.0, -30.0],
    ];
    let t: [u32; 60] = [
        4, 5, 0, 10, 6, 11, 4, 0, 1, 10, 7, 6, 4, 1, 2, 10, 8, 7, 4, 2, 3, 10, 9, 8, 0, 7, 1, 0, 6,
        7, 1, 8, 2, 1, 7, 8, 2, 9, 3, 2, 8, 9, 3, 10, 4, 3, 9, 10, 4, 11, 5, 4, 10, 11, 5, 6, 0, 5,
        11, 6,
    ];
    let mesh = Mesh::from_triangles(&p, &t).unwrap();
    s.objects.push(std::sync::Arc::new(SessionObject {
        name: "bracket".into(),
        mesh,
        skeleton: None,
        selection: Selection::empty(),
        modifiers: crate::modifiers::ModifierStack::new(),
        uv0_generated: false,
        pose: None,
        hair: None,
        curve: None,
        shape_keys: Vec::new(),
        creature: None,
        hidden: false,
        node: None,
        built: None,
        gen: super::Gen::fresh(),
    }));
}

/// Agent benchmark ms_bracket, step 3: a 4 mm round on the top front edge
/// after two drilled holes and a slot. The `between` selection also takes
/// the holes' and the slot's rim facets (their walls face +z), whose tiny
/// edges cannot take 4 mm; the clamp used to shrink every edge to 3.5%,
/// the 80 mm top edge included. Now only those rims are clamped.
#[cfg(feature = "boolean")]
#[test]
fn bevel_clamp_is_local_bench_bracket() {
    let mut s = Session::new();
    bench_bracket(&mut s);
    ok(
        &mut s,
        json!([
            {"op":"create_primitive","kind":"cylinder","name":"c1","radius":4,"height":20,"segments":48,"center":[-25,4,-10]},
            {"op":"create_primitive","kind":"cylinder","name":"c2","radius":4,"height":20,"segments":48,"center":[25,4,-10]},
            {"op":"boolean","object":"bracket","with":"c1","mode":"difference"},
            {"op":"boolean","object":"bracket","with":"c2","mode":"difference"},
            {"op":"delete_object","object":"c1"},
            {"op":"delete_object","object":"c2"}
        ]),
    );
    ok(
        &mut s,
        json!([
            {"op":"create_primitive","kind":"cube","name":"sb","size":[32,8,20],"center":[0,40,26]},
            {"op":"create_primitive","kind":"cylinder","name":"sl","radius":4,"height":20,"segments":48,"center":[-16,40,26]},
            {"op":"transform","object":"sl","target":"object","rotate_deg":[90,0,0],"pivot":"bbox_center"},
            {"op":"create_primitive","kind":"cylinder","name":"sr","radius":4,"height":20,"segments":48,"center":[16,40,26]},
            {"op":"transform","object":"sr","target":"object","rotate_deg":[90,0,0],"pivot":"bbox_center"},
            {"op":"boolean","object":"bracket","with":"sb","mode":"difference"},
            {"op":"boolean","object":"bracket","with":"sl","mode":"difference"},
            {"op":"boolean","object":"bracket","with":"sr","mode":"difference"},
            {"op":"delete_object","object":"sb"},
            {"op":"delete_object","object":"sl"},
            {"op":"delete_object","object":"sr"}
        ]),
    );
    assert!(
        winding(&s, "bracket", [0.0, 59.6, 29.6]) > 0.5,
        "corner solid before"
    );
    let r = ok(
        &mut s,
        json!({"op":"bevel","object":"bracket","select":{"edges":"between","a":{"faces_facing":[0,1,0]},"b":{"faces_facing":[0,0,1]}},"width":4,"segments":16,"profile":0.5}),
    );
    assert_eq!(r["edges"], 16, "the selector's edge count is in the reply");
    let w = warnings(&r);
    assert!(w.contains("clamped to as little as"), "{w}");
    assert!(w.contains("on 15 of the 16 bevelled edges"), "{w}");
    assert!(w.contains("the other 1 keeps the full width"), "{w}");
    // The top edge got the full 4 mm round: the corner is cut away, the
    // material 4 mm in is kept.
    for x in [-20.0, 0.0, 20.0, 35.0] {
        assert!(
            winding(&s, "bracket", [x, 59.6, 29.6]) < 0.5,
            "x {x}: corner cut"
        );
    }
    for q in [[0.0, 59.5, 27.0], [0.0, 59.6, 22.4], [0.0, 46.0, 26.0]] {
        assert!(winding(&s, "bracket", q) > 0.5, "{q:?} solid");
    }
    let v = ok(
        &mut s,
        json!({"op":"query","object":"bracket","include":["volume","validate","closed"]}),
    );
    assert_eq!(v["query"]["closed"], true);
    assert_eq!(v["query"]["validate"]["valid"], true, "{v}");
    let vol = v["query"]["volume"].as_f64().unwrap();
    assert!((vol - 68150.9).abs() < 0.01 * 68150.9, "volume {vol}");
}

/// Minimal case: an L bracket with one small square hole through the
/// upright. The hole's floor rim (2.8 mm and 1.2 mm edges) is selected with
/// the top edge; it is clamped, the top edge is not.
#[cfg(feature = "boolean")]
#[test]
fn bevel_clamp_is_local_square_hole() {
    let mut s = Session::new();
    bench_bracket(&mut s);
    ok(
        &mut s,
        json!([
            {"op":"create_primitive","kind":"cube","name":"sb","size":[4,4,20],"center":[0,40,26]},
            {"op":"boolean","object":"bracket","with":"sb","mode":"difference"},
            {"op":"delete_object","object":"sb"}
        ]),
    );
    let r = ok(
        &mut s,
        json!({"op":"bevel","object":"bracket","select":{"edges":"between","a":{"faces_facing":[0,1,0]},"b":{"faces_facing":[0,0,1]}},"width":4,"segments":1}),
    );
    let w = warnings(&r);
    assert!(w.contains("bevelled edges") && w.contains("keep"), "{w}");
    // Chamfer of the top front edge: 4 mm down and 4 mm in. The point
    // 1 mm in from both faces is cut; 3 mm in from both is kept.
    assert!(winding(&s, "bracket", [10.0, 59.0, 29.0]) < 0.5);
    assert!(winding(&s, "bracket", [10.0, 57.5, 27.5]) > 0.5);
}

/// Every edge bevel reply says how many edges it bevelled, brief ones too
/// (a brief bevel line is no longer dropped as an echo).
#[test]
fn bevel_reply_counts_edges() {
    let mut s = Session::new();
    cube(&mut s, "box");
    let r = run(
        &mut s,
        json!({"op":"bevel","object":"box","select":{"edges":"vertical"},"width":0.1,"reply":"brief"}),
    );
    assert_eq!(r["result"]["edges"], 4, "{r}");
    let r = run(
        &mut s,
        json!([{"op":"create_primitive","kind":"cube","name":"b2","reply":"brief"},
               {"op":"bevel","object":"b2","select":{"edges":"vertical"},"width":0.1,"reply":"brief"}]),
    );
    let lines = r["results"].as_array().expect("results");
    assert!(
        lines.iter().any(|l| l["op"] == "bevel" && l["edges"] == 4),
        "{r}"
    );
    // Vertex bevels have no edge count.
    let r = ok(
        &mut s,
        json!({"op":"bevel","object":"box","select":{"edges":"vertical"},"affect":"vertices","width":0.05}),
    );
    assert!(r.get("edges").is_none(), "{r}");
}

/// `apply_modifier` bakes what the stack showed, and its reply describes
/// the object as the command leaves it: the baked entries are gone before
/// the stats are read, so nothing is applied twice.
#[test]
fn apply_reply_describes_the_object_after_it() {
    let kinds = [
        json!({"type":"array","count":7,"offset":[1.5,0,0]}),
        json!({"type":"subdivide","levels":2}),
        json!({"type":"bevel","width":0.05,"segments":2,"angle_deg":20}),
        json!({"type":"mirror","axis":"x"}),
        json!({"type":"solidify","thickness":0.1}),
    ];
    let check = |s: &mut Session, r: &Value, left: usize, what: &str| {
        let o = s.object("a").unwrap();
        assert_eq!(o.modifiers.len(), left, "{what}");
        let ev = o.evaluated();
        let st = r["stats"].clone();
        assert_eq!(st["tris"], ev.to_triangles().len(), "{what}");
        assert_eq!(st["vertices"], ev.num_vertices(), "{what}");
        assert_eq!(st["faces"], ev.num_faces(), "{what}");
        assert_eq!(st["cage_tris"].is_null(), left == 0, "{what}");
        assert_eq!(r["modifiers"]["evaluated"]["faces"], st["faces"], "{what}");
        assert_eq!(r["modifiers"]["stages"].as_array().unwrap().len(), left, "{what}");
        let q = ok(s, json!({"op":"query","object":"a","include":["counts","bbox"]}));
        let q = &q["query"];
        assert_eq!(st["bbox"], q["bbox"], "{what}");
        assert_eq!(st["cage_bbox"], q["cage_bbox"], "{what}");
        for k in ["vertices", "edges", "faces"] {
            assert_eq!(r["counts"][k], q["counts"][k], "{what} {k}");
        }
        if left > 0 {
            let e = &q["counts"]["evaluated"];
            assert_eq!(st["tris"], e["triangles"], "{what}");
            assert_eq!(st["cage_tris"], q["counts"]["triangles"], "{what}");
            assert_eq!(st["cage_vertices"], q["counts"]["vertices"], "{what}");
            assert_eq!(st["cage_faces"], q["counts"]["faces"], "{what}");
        } else {
            assert_eq!(st["tris"], q["counts"]["triangles"], "{what}");
        }
    };
    let made = |stack: &[Value]| {
        let mut s = Session::new();
        cube(&mut s, "a");
        // Off the mirror plane, so the mirror doubles it.
        ok(&mut s, json!({"op":"transform","object":"a","target":"object","translate":[1,0,0]}));
        ok(&mut s, json!({"op":"set_modifiers","object":"a","modifiers":stack}));
        s
    };
    for k in &kinds {
        for all in [false, true] {
            let mut s = made(std::slice::from_ref(k));
            let shown = s.object("a").unwrap().evaluated();
            let cmd = if all { json!({"op":"apply_modifier","object":"a","all":true}) } else { json!({"op":"apply_modifier","object":"a"}) };
            let r = ok(&mut s, cmd);
            // Bit for bit (`==` takes -0 for +0).
            assert_eq!(format!("{shown:?}"), format!("{:?}", s.object("a").unwrap().mesh), "{k}");
            check(&mut s, &r, 0, &format!("{k} all {all}"));
        }
        // The middle one of three, alone: the other two stay.
        let shift = json!({"type":"transform","translate":[0,0.5,0]});
        let array = json!({"type":"array","count":3,"offset":[0,0,4]});
        let mut s = made(&[shift.clone(), k.clone(), array.clone()]);
        let mut alone = made(std::slice::from_ref(k));
        let r = ok(&mut s, json!({"op":"apply_modifier","object":"a","index":1}));
        assert!(warnings(&r).contains("not baked"), "{r}");
        ok(&mut alone, json!({"op":"apply_modifier","object":"a"}));
        let (a, b) = (&s.object("a").unwrap().mesh, &alone.object("a").unwrap().mesh);
        assert_eq!(format!("{a:?}"), format!("{b:?}"), "{k}");
        check(&mut s, &r, 2, &format!("{k} of three"));
        // All three at once.
        let mut s = made(&[shift, k.clone(), array]);
        let shown = s.object("a").unwrap().evaluated();
        let r = ok(&mut s, json!({"op":"apply_modifier","object":"a","all":true}));
        assert_eq!(format!("{shown:?}"), format!("{:?}", s.object("a").unwrap().mesh), "{k}");
        check(&mut s, &r, 0, &format!("three, {k}"));
    }
}

/// A refused `apply_modifier` leaves the mesh, the stack, the selection and
/// the history as they were, whether the modifier itself fails or the
/// result is refused after the entry was already taken off the stack.
#[test]
fn a_refused_apply_changes_nothing() {
    let state = |s: &Session| {
        let o = s.object("a").unwrap();
        format!("{:?} {:?} {:?} {:?}", o.mesh, o.modifiers.entries(), o.selection, s.history())
    };
    // The target is gone, so the modifier fails.
    let mut s = Session::new();
    cube(&mut s, "a");
    cube(&mut s, "target");
    ok(&mut s, json!({"op":"select","object":"a","select":{"faces":[1,2]}}));
    ok(
        &mut s,
        json!({"op":"add_modifier","object":"a","modifier":{"type":"shrinkwrap","target":"target"}}),
    );
    ok(&mut s, json!({"op":"delete_object","object":"target"}));
    let before = state(&s);
    let e = err(&mut s, json!({"op":"apply_modifier","object":"a","index":0}));
    assert_eq!(e["code"], "op_failed", "{e}");
    assert_eq!(state(&s), before);
    // The two scales cancel out; the second alone goes past the largest
    // coordinate, which is found on the finished object.
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"a","size":100000}));
    ok(&mut s, json!({"op":"select","object":"a","select":{"faces":[1,2]}}));
    let small = json!({"type":"transform","scale":[1e-6,1e-6,1e-6]});
    let big = json!({"type":"transform","scale":[1e5,1e5,1e5]});
    ok(&mut s, json!({"op":"set_modifiers","object":"a","modifiers":[small, big]}));
    let before = state(&s);
    let e = err(&mut s, json!({"op":"apply_modifier","object":"a","index":1}));
    assert_eq!(e["field"], "result", "{e}");
    assert_eq!(state(&s), before);
    // Undo of one that went through brings the entries back.
    let r = ok(&mut s, json!({"op":"apply_modifier","object":"a","index":0}));
    assert_eq!(r["modifiers"]["stack"].as_array().unwrap().len(), 1);
    ok(&mut s, json!({"op":"undo"}));
    let o = s.object("a").unwrap();
    assert_eq!(o.modifiers.len(), 2);
    assert!(before.starts_with(&format!("{:?} {:?} {:?}", o.mesh, o.modifiers.entries(), o.selection)));
}
