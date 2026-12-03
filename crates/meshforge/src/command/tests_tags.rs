//! Face tags and edge selectors: primitives and ops write tags, tags follow
//! faces through edits, `{"tag":..}` selects them, edge selectors replace
//! vertex-id pairs. Props only.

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
    let out = run(s, cmd.clone());
    assert_eq!(out["ok"], false, "command {cmd} should fail: {out}");
    out["error"].clone()
}

fn tags_of(s: &mut Session, o: &str) -> Value {
    ok(s, json!({"op":"query","object":o,"include":["tags"]}))["query"]["tags"].clone()
}

fn cube(s: &mut Session, name: &str) -> Value {
    ok(
        s,
        json!({"op":"create_primitive","kind":"cube","name":name}),
    )
}

#[test]
fn primitives_tag_their_faces() {
    let mut s = Session::new();
    let r = cube(&mut s, "box");
    assert_eq!(
        r["new_tags"],
        json!(["back", "bottom", "front", "left", "right", "side", "top"])
    );
    assert_eq!(
        tags_of(&mut s, "box"),
        json!({"back":1,"bottom":1,"front":1,"left":1,"right":1,"side":4,"top":1})
    );
    // The cube's documented faces: 3 is +Y, 5 is +X.
    let q = ok(
        &mut s,
        json!({"op":"query","object":"box","include":["faces"],"faces":[3,5]}),
    );
    assert_eq!(q["query"]["faces"][0]["tags"], json!(["top"]));
    assert_eq!(q["query"]["faces"][1]["tags"], json!(["side", "right"]));
    // Default query includes the tags.
    let q = ok(&mut s, json!({"op":"query","object":"box"}));
    assert_eq!(q["query"]["tags"]["top"], 1);

    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"c","segments":8,"center":[3,0,0]}),
    );
    assert_eq!(
        tags_of(&mut s, "c"),
        json!({"bottom":1,"cap":2,"side":8,"top":1})
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cone","name":"k","segments":6}),
    );
    assert_eq!(tags_of(&mut s, "k"), json!({"bottom":1,"cap":1,"side":6}));
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","segments":8,"rings":4}),
    );
    assert_eq!(tags_of(&mut s, "ball"), json!({"bottom":16,"top":16}));
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"capsule","name":"cap","segments":8,"rings":2}),
    );
    assert_eq!(
        tags_of(&mut s, "cap"),
        json!({"bottom":16,"cap":32,"side":8,"top":16})
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":2,"ny":3}),
    );
    assert_eq!(tags_of(&mut s, "g"), json!({"front":6}));
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"torus","name":"t","segments":8,"rings":6}),
    );
    let t = tags_of(&mut s, "t");
    assert_eq!(
        t["top"].as_u64().unwrap() + t["bottom"].as_u64().unwrap() + t["side"].as_u64().unwrap_or(0),
        48
    );
}

#[test]
fn select_by_tag_combines_with_modes() {
    let mut s = Session::new();
    cube(&mut s, "box");
    let r = ok(
        &mut s,
        json!({"op":"select","object":"box","select":{"tag":"top"}}),
    );
    assert_eq!(r["selection"]["ids"], json!([3]));
    let r = ok(
        &mut s,
        json!({"op":"select","object":"box","select":{"tag":"side"},"mode":"add"}),
    );
    assert_eq!(r["selection"]["count"], 5);
    let r = ok(
        &mut s,
        json!({"op":"select","object":"box","select":{"tag":"front"},"mode":"subtract"}),
    );
    assert_eq!(r["selection"]["count"], 4);
    let r = ok(
        &mut s,
        json!({"op":"select","object":"box","select":{"tag":"left"},"mode":"intersect"}),
    );
    assert_eq!(r["selection"]["ids"], json!([4]));
    // A built-in tag no face has: empty with a warning naming the tags here.
    let r = ok(
        &mut s,
        json!({"op":"select","object":"box","select":{"tag":"bevel"}}),
    );
    assert_eq!(r["selection"]["count"], 0);
    let w = r["warnings"][0].as_str().unwrap();
    assert!(w.contains("no face of 'box' has tag 'bevel'") && w.contains("top"), "{w}");
    // A name that is not a tag: an error listing the tags.
    let e = err(
        &mut s,
        json!({"op":"select","object":"box","select":{"tag":"tops"}}),
    );
    assert_eq!(e["code"], "invalid_argument");
    assert_eq!(e["field"], "select.tag");
    assert!(e["valid_range"].as_str().unwrap().contains("top"), "{e}");
    // tag is a selector key like any other: exactly one per select.
    let e = err(
        &mut s,
        json!({"op":"select","object":"box","select":{"tag":"top","all":true}}),
    );
    assert_eq!(e["code"], "parse");
}

#[test]
fn extrude_and_inset_tag_new_faces() {
    let mut s = Session::new();
    cube(&mut s, "box");
    ok(
        &mut s,
        json!({"op":"select","object":"box","select":{"tag":"top"}}),
    );
    let r = ok(
        &mut s,
        json!({"op":"extrude","object":"box","distance":0.5}),
    );
    assert_eq!(r["new_tags"], json!(["extrude_wall", "extruded"]));
    assert_eq!(
        tags_of(&mut s, "box"),
        json!({"back":1,"bottom":1,"extrude_wall":4,"extruded":1,"front":1,"left":1,"right":1,"side":4,"top":1})
    );
    // The cap is still the top, and the walls are not.
    let r = ok(
        &mut s,
        json!({"op":"select","object":"box","select":{"tag":"top"}}),
    );
    assert_eq!(r["selection"]["ids"], json!([3]));
    // A second extrude reports no new tags.
    let r = ok(
        &mut s,
        json!({"op":"extrude","object":"box","distance":0.2}),
    );
    assert!(r.get("new_tags").is_none(), "{r}");
    assert_eq!(tags_of(&mut s, "box")["extrude_wall"], 8);

    let mut s = Session::new();
    cube(&mut s, "crate");
    ok(
        &mut s,
        json!({"op":"select","object":"crate","select":{"tag":"front"}}),
    );
    let r = ok(
        &mut s,
        json!({"op":"inset","object":"crate","thickness":0.1,"depth":-0.05}),
    );
    assert_eq!(r["new_tags"], json!(["inset", "inset_wall"]));
    let t = tags_of(&mut s, "crate");
    // The ring stays on the front; the inset face is front + inset.
    assert_eq!((t["inset"].clone(), t["inset_wall"].clone()), (json!(1), json!(4)));
    assert_eq!((t["front"].clone(), t["side"].clone()), (json!(5), json!(8)));
}

#[test]
fn tags_survive_subdivide_loop_cut_mirror_merge_and_decimate() {
    let mut s = Session::new();
    cube(&mut s, "box");
    ok(&mut s, json!({"op":"loop_cut","object":"box","edge":[0,1],"cuts":2}));
    let t = tags_of(&mut s, "box");
    let total: u64 = ["top", "bottom", "left", "right", "front", "back"]
        .iter()
        .map(|k| t[*k].as_u64().unwrap())
        .sum();
    assert_eq!(total, 14, "{t}");
    ok(&mut s, json!({"op":"subdivide","object":"box"}));
    let t = tags_of(&mut s, "box");
    assert_eq!(t["side"].as_u64().unwrap() + t["top"].as_u64().unwrap() + t["bottom"].as_u64().unwrap(), 56);
    ok(
        &mut s,
        json!({"op":"mirror","object":"box","axis":"x","merge_distance":0.001}),
    );
    ok(
        &mut s,
        json!({"op":"merge_by_distance","object":"box","distance":0.0001}),
    );
    let before = tags_of(&mut s, "box");
    assert!(before["top"].as_u64().unwrap() > 0);
    ok(&mut s, json!({"op":"decimate","object":"box","ratio":0.5}));
    let after = tags_of(&mut s, "box");
    let faces = ok(&mut s, json!({"op":"query","object":"box"}))["counts"]["faces"]
        .as_u64()
        .unwrap();
    // Every surviving face still has a position tag.
    let tagged = ["top", "bottom", "side"]
        .iter()
        .map(|k| after[*k].as_u64().unwrap_or(0))
        .sum::<u64>();
    assert_eq!(tagged, faces, "{after}");
}

#[test]
fn bevel_by_edge_selectors() {
    let mut s = Session::new();
    cube(&mut s, "box");
    // The top rim.
    let r = ok(
        &mut s,
        json!({"op":"bevel","object":"box","select":{"edges":"border","of":{"tag":"top"}},"width":0.1}),
    );
    assert_eq!(r["new_tags"], json!(["bevel"]));
    assert_eq!(r["selection"]["count"], 4, "{r}"); // one strip per rim edge
    let t = tags_of(&mut s, "box");
    assert_eq!((t["bevel"].clone(), t["top"].clone()), (json!(4), json!(1)));

    // between top and side is the same rim; vertical / horizontal / all.
    let count = |sel: Value| -> u64 {
        let mut s = Session::new();
        cube(&mut s, "b");
        let r = ok(
            &mut s,
            json!({"op":"bevel","object":"b","select":sel,"width":0.05}),
        );
        r["selection"]["count"].as_u64().unwrap()
    };
    assert_eq!(count(json!({"edges":"between","a":{"tag":"top"},"b":{"tag":"side"}})), 4);
    assert_eq!(count(json!({"edges":"between","a":{"tag":"side"},"b":{"tag":"top"}})), 4);
    assert_eq!(count(json!({"edges":"vertical"})), 4);
    // 8 horizontal edges, one strip each.
    assert_eq!(count(json!({"edges":"horizontal","within_deg":5})), 8);
    assert_eq!(count(json!({"sharper_than_deg":30})), count(json!({"all":true})));
    // border without of: the current face selection.
    let mut s = Session::new();
    cube(&mut s, "b");
    ok(&mut s, json!({"op":"select","object":"b","select":{"tag":"bottom"}}));
    let r = ok(
        &mut s,
        json!({"op":"bevel","object":"b","select":{"edges":"border"},"width":0.05}),
    );
    assert_eq!(r["selection"]["count"], 4);
    // A selector that matches nothing is a no-op with a warning.
    let r = ok(
        &mut s,
        json!({"op":"bevel","object":"b","select":{"edges":"boundary"},"width":0.05}),
    );
    assert!(r["warnings"][0].as_str().unwrap().contains("matched no edges"), "{r}");
}

#[test]
fn edge_selector_errors_say_how_to_fix() {
    let mut s = Session::new();
    cube(&mut s, "b");
    let bevel = |sel: Value| json!({"op":"bevel","object":"b","select":sel,"width":0.05});
    let e = err(&mut s, bevel(json!({"edges":"border","within_deg":5})));
    assert_eq!(e["code"], "parse");
    assert!(e["message"].as_str().unwrap().contains("within_deg only applies"), "{e}");
    let e = err(&mut s, bevel(json!({"edges":"between","a":{"tag":"top"}})));
    assert!(e["message"].as_str().unwrap().contains("needs both a and b"), "{e}");
    let e = err(&mut s, bevel(json!({"edges":"diagonal"})));
    assert_eq!(e["code"], "parse");
    let e = err(&mut s, bevel(json!({"edges":"vertical","within_deg":120})));
    assert_eq!(e["field"], "select.within_deg");
    let e = err(&mut s, bevel(json!({"edges":"border","of":{"tag":"lid"}})));
    assert_eq!(e["field"], "select.of.tag");
    let e = err(
        &mut s,
        bevel(json!({"edges":"border","of":{"all":true,"domain":"vertices"}})),
    );
    assert_eq!(e["field"], "select.of");
    let e = err(&mut s, bevel(json!({"edges":"border","of":{"tags":"top"}})));
    assert_eq!(e["field"], "select.of.tags", "{e}");
}

#[cfg(feature = "boolean")]
#[test]
fn boolean_cut_walls() {
    let mut s = Session::new();
    cube(&mut s, "plate");
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"drill","radius":0.2,"height":2,"segments":12}),
    );
    let r = ok(
        &mut s,
        json!({"op":"boolean","object":"plate","with":"drill","mode":"difference"}),
    );
    assert_eq!(r["new_tags"], json!(["cut_wall"]));
    let t = tags_of(&mut s, "plate");
    // The drill's 12 sides, triangulated where they were cut.
    assert!(t["cut_wall"].as_u64().unwrap() >= 12, "{t}");
    assert!(t.get("cap").is_none(), "the cutter's caps are not the plate's: {t}");
    // Cut walls carry nothing else, and the temporary mark is gone.
    let m = &s.object("plate").unwrap().mesh;
    let l = m.attr(AttrDomain::Face, tags::TAG_LAYER).unwrap().as_i32().unwrap();
    for f in m.faces() {
        let x = l[f.index()] as u32;
        assert_eq!(x >> 31, 0);
        if x & (1 << 13) != 0 {
            assert_eq!(x, 1 << 13);
        }
    }
    // The hole's rim is selectable without ids.
    let r = ok(
        &mut s,
        json!({"op":"bevel","object":"plate","select":{"edges":"between","a":{"tag":"top"},"b":{"tag":"cut_wall"}},"width":0.02}),
    );
    assert!(r["selection"]["count"].as_u64().unwrap() >= 12, "{r}");
    // A union keeps the other object's tags.
    let mut s = Session::new();
    cube(&mut s, "a");
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cylinder","name":"post","radius":0.2,"height":2,"segments":8,"center":[0,1,0]}),
    );
    ok(
        &mut s,
        json!({"op":"boolean","object":"a","with":"post","mode":"union"}),
    );
    let t = tags_of(&mut s, "a");
    assert!(t.get("cut_wall").is_none() && t["cap"] == 1, "{t}");
}

#[test]
fn tags_do_not_change_exports_and_undo_with_the_geometry() {
    let mut s = Session::new();
    cube(&mut s, "box");
    ok(&mut s, json!({"op":"select","object":"box","select":{"tag":"top"}}));
    ok(&mut s, json!({"op":"extrude","object":"box","distance":0.3}));
    ok(
        &mut s,
        json!({"op":"bevel","object":"box","select":{"edges":"border","of":{"tag":"extruded"}},"width":0.05,"segments":2}),
    );
    let glb = |s: &mut Session| ok(s, json!({"op":"export_glb"}))["glb_base64"].clone();
    let with_tags = glb(&mut s);
    let i = s.find("box").unwrap();
    assert!(s.objects[i].mesh.remove_attr(AttrDomain::Face, tags::TAG_LAYER).is_some());
    assert_eq!(glb(&mut s), with_tags, "tags must not change the exported file");
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(tags_of(&mut s, "box")["extruded"], 1);
    ok(&mut s, json!({"op":"undo"}));
    assert!(tags_of(&mut s, "box").get("extruded").is_none());
}
