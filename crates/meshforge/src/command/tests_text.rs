//! `create_text` and the `tag` selector.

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

#[test]
fn create_text_makes_a_closed_tagged_solid() {
    let mut s = Session::new();
    let r = ok(
        &mut s,
        json!({"op":"create_text","text":"OPEN 24h","name":"sign","size":0.5,"depth":0.1,"center":[0,2,0]}),
    );
    assert_eq!(r["object"], "sign");
    assert_eq!(r["created_objects"], json!(["sign"]));
    assert_eq!(r["text"]["glyphs"], 7);
    assert!(r["text"].get("drawn").is_none(), "all drawn: not sent");
    assert_eq!(r["text"]["font"], "builtin");
    assert!(r.get("warnings").is_none(), "{r}");
    let bb = &r["stats"]["bbox"];
    assert!((bb["size"][1].as_f64().unwrap() - 0.5).abs() < 1e-5, "{bb}");
    assert!((bb["size"][2].as_f64().unwrap() - 0.1).abs() < 1e-5, "{bb}");
    assert!(
        (bb["center"][1].as_f64().unwrap() - 2.0).abs() < 1e-5,
        "{bb}"
    );
    let q = ok(
        &mut s,
        json!({"op":"query","object":"sign","include":["validate","counts"]}),
    );
    assert_eq!(q["query"]["validate"]["valid"], true, "{q}");
    assert_eq!(q["query"]["counts"]["boundary_loops"], 0, "{q}");
    // Tags: front faces face +Z, back -Z; together with side they cover all.
    let mut total = 0;
    for (tag, z) in [("front", 1.0), ("back", -1.0), ("side", 0.0)] {
        let r = ok(
            &mut s,
            json!({"op":"select","object":"sign","select":{"tag":tag}}),
        );
        let n = r["selection"]["count"].as_u64().unwrap();
        assert!(n > 0, "{tag}");
        total += n;
        if z != 0.0 {
            let r2 = ok(
                &mut s,
                json!({"op":"select","object":"sign","select":{"faces_facing":[0,0,z],"within_deg":1}}),
            );
            assert_eq!(r2["selection"]["count"].as_u64().unwrap(), n, "{tag}");
        }
    }
    assert_eq!(total, r["counts"]["faces"].as_u64().unwrap());
    // Undo removes it.
    ok(&mut s, json!({"op":"undo"}));
    assert!(s.object("sign").is_none());
}

#[test]
fn create_text_per_glyph_and_prediction() {
    let mut s = Session::new();
    let cmd = json!({"op":"create_text","text":"Hi!\nok","name":"t","per_glyph":true,"align":"left","valign":"baseline"});
    let c: Command = serde_json::from_value(cmd.clone()).unwrap();
    let predicted = s.predict_faces(&c).unwrap();
    let r = ok(&mut s, cmd);
    assert_eq!(
        r["created_objects"],
        json!(["t/0", "t/1", "t/2", "t/3", "t/4"])
    );
    assert!(r.get("changed_objects").is_none(), "names sent once: {r}");
    assert!(r["text"].get("drawn").is_none());
    assert_eq!(r["text"]["lines"], 2);
    let faces: u64 = s.objects().iter().map(|o| o.mesh.num_faces() as u64).sum();
    assert_eq!(faces, predicted);
    // Left aligned, baseline at 0: 'H' starts at x = 0, sits on y = 0.
    let h = s.object("t/0").unwrap().mesh.bounding_box().unwrap();
    assert!(h.min[0].abs() < 1e-6 && h.min[1].abs() < 1e-6, "{h:?}");
    // Names taken: the whole command fails and changes nothing.
    let e = err(
        &mut s,
        json!({"op":"create_text","text":"ab","name":"t","per_glyph":true}),
    );
    assert_eq!(e["code"], "object_exists", "{e}");
    assert_eq!(s.objects().len(), 5);
}

#[test]
fn create_text_errors_and_warnings() {
    let mut s = Session::new();
    let r = ok(&mut s, json!({"op":"create_text","text":"Café"}));
    assert_eq!(r["object"], "text");
    assert_eq!(r["text"]["missing"], "é");
    let w = r["warnings"][0].as_str().unwrap();
    assert!(w.contains("é") && w.contains("A-Z"), "{w}");
    let e = err(&mut s, json!({"op":"create_text","text":"   "}));
    assert_eq!(e["code"], "invalid_argument");
    assert_eq!(e["field"], "text");
    let e = err(&mut s, json!({"op":"create_text","text":"ééé"}));
    assert!(e["message"].as_str().unwrap().contains("missing"), "{e}");
    let e = err(&mut s, json!({"op":"create_text","text":"A","size":0}));
    assert_eq!(e["field"], "size");
    let e = err(&mut s, json!({"op":"create_text","text":"A","depth":-1}));
    assert_eq!(e["field"], "depth");
    let e = err(
        &mut s,
        json!({"op":"create_text","text":"A","align":"middle"}),
    );
    assert_eq!(e["code"], "parse");
    for bad in [-1.5, 10.5] {
        let e = err(
            &mut s,
            json!({"op":"create_text","text":"A","letter_spacing":bad}),
        );
        assert_eq!(e["field"], "letter_spacing", "{e}");
    }
    let long: String = "a".repeat(crate::text::MAX_CHARS + 1);
    let e = err(&mut s, json!({"op":"create_text","text":long}));
    assert_eq!(e["field"], "text");
    let r = ok(
        &mut s,
        json!({"op":"create_text","text":"AB","letter_spacing":-0.3}),
    );
    assert!(
        r["warnings"][0].as_str().unwrap().contains("overlap"),
        "{r}"
    );
    // Budget: refused before anything is built.
    ok(&mut s, json!({"op":"set_limits","max_faces":100}));
    let e = err(
        &mut s,
        json!({"op":"create_text","text":"Hello world","name":"big"}),
    );
    assert_eq!(e["code"], "budget_exceeded");
    assert_eq!(e["field"], "text");
    assert!(s.object("big").is_none());
}

#[test]
fn tag_selector() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_text","text":"Ho","name":"o"}));
    // {"tag":"front"} selects exactly the letter faces facing +Z.
    let front = ok(
        &mut s,
        json!({"op":"select","object":"o","select":{"tag":"front"}}),
    )["selection"]["count"]
        .as_u64()
        .unwrap();
    let m = &s.object("o").unwrap().mesh;
    let facing = m.faces().filter(|&f| m.face_normal(f)[2] > 0.999).count() as u64;
    assert!(front > 0);
    assert_eq!(front, facing);
    let q = ok(
        &mut s,
        json!({"op":"query","object":"o","include":["tags"]}),
    );
    let t = &q["query"]["tags"];
    assert_eq!(t["front"], front, "{t}");
    assert_eq!(t["back"], front, "{t}");
    assert!(t["side"].as_u64().unwrap() > 0, "{t}");
    // An unknown tag is an error that lists the tags.
    let e = err(
        &mut s,
        json!({"op":"select","object":"o","select":{"tag":"rim"}}),
    );
    assert_eq!(e["code"], "invalid_argument");
    assert!(e["message"].as_str().unwrap().contains("rim"), "{e}");
    // Edits follow the tag rules: the extruded caps stay front (and gain
    // extruded), the new walls are extrude_wall.
    let before = s.object("o").unwrap().mesh.num_faces() as u64;
    let r = ok(&mut s, json!({"op":"extrude","object":"o","distance":0.05}));
    let grown = r["counts"]["faces"].as_u64().unwrap() - before;
    let q = ok(
        &mut s,
        json!({"op":"query","object":"o","include":["tags"]}),
    );
    let t = &q["query"]["tags"];
    assert_eq!(t["front"], front, "{t}");
    assert_eq!(t["extruded"], front, "{t}");
    assert_eq!(t["extrude_wall"], grown, "{t}");
}

#[test]
fn create_text_exports() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_text","text":"Shop","name":"sign","depth":0.15}),
    );
    let r = ok(&mut s, json!({"op":"export_glb","objects":["sign"]}));
    assert!(r["glb_bytes"].as_u64().unwrap() > 1000, "{r}");
}

#[cfg(feature = "ttf")]
#[test]
fn load_font_and_create_text_with_it() {
    let mut s = Session::new();
    let data = crate::io::base64::encode(&crate::text::fixture::font());
    let r = ok(&mut s, json!({"op":"load_font","name":"sign","data":data}));
    assert_eq!(r["font"]["glyphs"], 4, "{r}");
    assert_eq!(r["font"]["loaded"], json!(["sign"]));
    assert!((r["font"]["cap_height_em"].as_f64().unwrap() - 0.7).abs() < 1e-6);
    assert_eq!(r["history"]["undo"], 0, "fonts are not undo steps");
    let cmd = json!({"op":"create_text","text":"HOI","font":"sign","name":"t","bevel":0.02,"bevel_segments":2,"depth":0.2});
    let c: Command = serde_json::from_value(cmd.clone()).unwrap();
    let predicted = s.predict_faces(&c).unwrap();
    let r = ok(&mut s, cmd);
    assert_eq!(r["text"]["font"], "sign");
    assert_eq!(r["text"]["glyphs"], 3);
    assert!((r["text"]["bevel"].as_f64().unwrap() - 0.02).abs() < 1e-6);
    assert_eq!(r["counts"]["faces"].as_u64().unwrap(), predicted);
    let q = ok(
        &mut s,
        json!({"op":"query","object":"t","include":["validate","counts"]}),
    );
    assert_eq!(q["query"]["validate"]["valid"], true, "{q}");
    assert_eq!(q["query"]["counts"]["boundary_loops"], 0);
    let r = ok(
        &mut s,
        json!({"op":"select","object":"t","select":{"tag":"bevel"}}),
    );
    assert!(r["selection"]["count"].as_u64().unwrap() > 0);
    // Missing characters and unknown fonts.
    let r = ok(
        &mut s,
        json!({"op":"create_text","text":"HAT","font":"sign"}),
    );
    assert_eq!(r["text"]["missing"], "AT");
    let e = err(&mut s, json!({"op":"create_text","text":"A","font":"nope"}));
    assert_eq!(e["field"], "font");
    assert!(e["hint"].as_str().unwrap().contains("load_font"), "{e}");
    // Bad input.
    let e = err(&mut s, json!({"op":"load_font","data":"bm90IGEgZm9udA=="}));
    assert_eq!(e["field"], "data");
    let e = err(&mut s, json!({"op":"load_font","path":"x.ttf"}));
    assert_eq!(e["field"], "path");
    let e = err(
        &mut s,
        json!({"op":"load_font","name":"builtin","data":data}),
    );
    assert_eq!(e["field"], "name");
    // Reloading a name replaces it, with a warning.
    let r = ok(&mut s, json!({"op":"load_font","name":"sign","data":data}));
    assert!(r["warnings"][0].as_str().unwrap().contains("replaced"));
}

#[test]
fn create_text_bevel_on_builtin() {
    let mut s = Session::new();
    let r = ok(
        &mut s,
        json!({"op":"create_text","text":"Gift Shop","bevel":0.03,"bevel_segments":3}),
    );
    assert!(r.get("warnings").is_none(), "{r}");
    let q = ok(
        &mut s,
        json!({"op":"query","object":"text","include":["validate","counts"]}),
    );
    assert_eq!(q["query"]["validate"]["valid"], true, "{q}");
    assert_eq!(q["query"]["counts"]["boundary_loops"], 0);
    // Too wide for the depth: narrowed, with a warning.
    let r = ok(
        &mut s,
        json!({"op":"create_text","text":"A","depth":0.1,"bevel":0.2}),
    );
    assert!(r["warnings"][0].as_str().unwrap().contains("0.45"), "{r}");
    let e = err(&mut s, json!({"op":"create_text","text":"A","bevel":-1}));
    assert_eq!(e["field"], "bevel");
    let e = err(
        &mut s,
        json!({"op":"create_text","text":"A","bevel_segments":0}),
    );
    assert_eq!(e["field"], "bevel_segments");
}

/// Bevels too narrow for the text grid are not silent: a dropped bevel and
/// a lowered ring count each warn.
#[test]
fn create_text_narrow_bevel_warnings() {
    let mut s = Session::new();
    // 0.0001 of a 1-unit cap is under one grid step (1/7168): left out.
    let r = ok(
        &mut s,
        json!({"op":"create_text","text":"HI","name":"thin","size":1,"depth":0.1,"bevel":0.0001,"bevel_segments":3}),
    );
    let w: Vec<&str> = r["warnings"]
        .as_array()
        .expect("warnings")
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(w.iter().any(|m| m.contains("left out on \"HI\"")), "{r}");
    assert!(!w.iter().any(|m| m.contains("lowered")), "{r}");
    // 0.002 is ~14 grid steps: too narrow for 16 rings, so fewer are used.
    let r = ok(
        &mut s,
        json!({"op":"create_text","text":"H","name":"narrow","size":1,"depth":0.1,"bevel":0.002,"bevel_segments":16}),
    );
    let w: Vec<&str> = r["warnings"]
        .as_array()
        .expect("warnings")
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(
        w.iter()
            .any(|m| m.starts_with("bevel_segments 16 lowered to 4: bevel too narrow")),
        "{r}"
    );
    assert!(!w.iter().any(|m| m.contains("left out")), "{r}");
    // A bevel wide enough for every ring: no warning.
    let r = ok(
        &mut s,
        json!({"op":"create_text","text":"H","name":"wide","size":1,"depth":0.1,"bevel":0.03,"bevel_segments":16}),
    );
    assert!(r.get("warnings").is_none(), "{r}");
}

#[cfg(feature = "ttf")]
#[test]
fn load_font_limits_and_hostile_fonts() {
    let mut s = Session::new();
    let b64 = |d: Vec<u8>| crate::io::base64::encode(&d);
    let data = b64(crate::text::fixture::font());
    for k in 0..super::text_cmd::MAX_FONTS {
        ok(
            &mut s,
            json!({"op":"load_font","name":format!("f{k}"),"data":data}),
        );
    }
    let e = err(
        &mut s,
        json!({"op":"load_font","name":"one_more","data":data}),
    );
    assert_eq!(e["field"], "name", "{e}");
    assert!(e["hint"].as_str().unwrap().contains("replace"), "{e}");
    // Replacing a loaded name is still fine at the limit.
    ok(&mut s, json!({"op":"load_font","name":"f0","data":data}));
    // Oversized data is refused before decoding.
    let big = "A".repeat((super::text_cmd::MAX_FONT_BYTES / 3 + 2) * 4);
    let e = err(&mut s, json!({"op":"load_font","name":"f1","data":big}));
    assert_eq!(e["field"], "data", "{e}");
    assert!(e["message"].as_str().unwrap().contains("MB"), "{e}");
    // Hostile glyphs: a clear error, nothing created, the session goes on.
    let mut s = Session::new();
    let stress = b64(crate::text::fixture::stress_font());
    ok(&mut s, json!({"op":"load_font","name":"x","data":stress}));
    let cmd = json!({"op":"create_text","text":"IC","font":"x","name":"t"});
    let c: Command = serde_json::from_value(cmd.clone()).unwrap();
    assert_eq!(
        s.predict_faces(&c),
        None,
        "no prediction for a failing text"
    );
    let e = err(&mut s, cmd);
    assert_eq!(e["code"], "invalid_argument", "{e}");
    assert_eq!(e["field"], "curve_segments", "{e}");
    assert!(
        e["message"].as_str().unwrap().contains("too complex"),
        "{e}"
    );
    assert!(s.object("t").is_none());
    let r = ok(
        &mut s,
        json!({"op":"create_text","text":"II","font":"x","name":"t"}),
    );
    assert_eq!(r["text"]["glyphs"], 2);
    // CFF (PostScript-outline) fonts are refused, with a way out.
    let e = err(
        &mut s,
        json!({"op":"load_font","name":"cff","data":b64(crate::text::fixture::cff_font())}),
    );
    assert_eq!(e["code"], "invalid_argument", "{e}");
    assert_eq!(e["field"], "font", "{e}");
    assert!(e["hint"].as_str().unwrap().contains("fonttools"), "{e}");
}

#[test]
fn text_tag_bits_are_the_builtin_tags() {
    use crate::text::{TAG_BACK, TAG_BEVEL, TAG_FRONT, TAG_LAYER, TAG_SIDE};
    assert_eq!(TAG_LAYER, super::tags::TAG_LAYER);
    let bit = |name: &str| {
        1i32 << super::tags::BUILTIN
            .iter()
            .position(|&n| n == name)
            .unwrap()
    };
    assert_eq!(TAG_FRONT, bit("front"));
    assert_eq!(TAG_BACK, bit("back"));
    assert_eq!(TAG_SIDE, bit("side"));
    assert_eq!(TAG_BEVEL, bit("bevel"));
}
