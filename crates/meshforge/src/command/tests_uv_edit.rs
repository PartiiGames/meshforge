//! `mark_seam`, `uv_pin`, `uv_relax` and the seam/pin options of
//! `uv_unwrap` through the command API.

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

fn can(s: &mut Session) {
    ok(
        s,
        json!({"op":"create_primitive","kind":"cylinder","name":"can","segments":16}),
    );
}

fn seams(s: &mut Session) -> Value {
    ok(s, json!({"op":"query","object":"can","include":["seams"]}))["query"]["seams"].clone()
}

#[test]
fn mark_seam_ways_undo_and_query() {
    let mut s = Session::new();
    can(&mut s);
    let r = ok(
        &mut s,
        json!({"op":"mark_seam","object":"can","select":{"edges":"border","of":{"tag":"top"}}}),
    );
    assert_eq!(r["seams"], json!({"changed":16,"total":16}), "{r}");
    let q = seams(&mut s);
    assert_eq!(q["count"], 16);
    assert_eq!(q["edges"].as_array().unwrap().len(), 16);
    // One rim edge again, by id pair.
    let edge0 = q["edges"][0].clone();
    let r = ok(
        &mut s,
        json!({"op":"mark_seam","object":"can","edges":[edge0]}),
    );
    assert_eq!(r["seams"]["changed"], 0);
    assert!(
        r["warnings"][0].as_str().unwrap().contains("already"),
        "{r}"
    );
    // Clear, then undo the clear.
    let r = ok(
        &mut s,
        json!({"op":"mark_seam","object":"can","edges":[edge0],"clear":true}),
    );
    assert_eq!(r["seams"], json!({"changed":1,"total":15}));
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(seams(&mut s)["count"], 16);
    // From the selection: the border of the bottom cap.
    ok(
        &mut s,
        json!({"op":"select","object":"can","select":{"tag":"bottom"}}),
    );
    let r = ok(&mut s, json!({"op":"mark_seam","object":"can"}));
    assert_eq!(r["seams"], json!({"changed":16,"total":32}));
    // Two sources at once: an error naming the second.
    let e = err(
        &mut s,
        json!({"op":"mark_seam","object":"can","edges":[[0,1]],"from_uv":"uv0"}),
    );
    assert_eq!(e["field"], "from_uv", "{e}");
    let e = err(
        &mut s,
        json!({"op":"mark_seam","object":"can","from_uv":"uv7"}),
    );
    assert_eq!(e["field"], "from_uv", "{e}");
    // Seams cut in method seams: two caps plus the tube (cut once more to
    // flatten it).
    let r = ok(
        &mut s,
        json!({"op":"uv_unwrap","object":"can","method":"seams"}),
    );
    assert_eq!(r["uv"]["charts"], 3, "{r}");
    assert_eq!(r["uv"]["flipped"], 0);
    // Seams from the UV layer: every cut, including the tube's.
    ok(
        &mut s,
        json!({"op":"mark_seam","object":"can","select":{"all":true},"clear":true}),
    );
    assert_eq!(seams(&mut s)["count"], 0);
    let r = ok(
        &mut s,
        json!({"op":"mark_seam","object":"can","from_uv":"uv0"}),
    );
    assert_eq!(r["seams"]["total"], 33, "{r}");
    // Brief replies keep the payload.
    let r = ok(
        &mut s,
        json!({"op":"mark_seam","object":"can","edges":[edge0],"clear":true,"reply":"brief"}),
    );
    assert_eq!(r["seams"]["changed"], 1, "{r}");
}

#[test]
fn nothing_matched_warns() {
    let mut s = Session::new();
    can(&mut s);
    let r = ok(&mut s, json!({"op":"mark_seam","object":"can"}));
    assert_eq!(r["seams"], json!({"changed":0,"total":0}));
    assert!(
        r["warnings"][0]
            .as_str()
            .unwrap()
            .contains("no edges matched"),
        "{r}"
    );
}

#[test]
fn seams_survive_subdivide_and_round_trip_glb() {
    let mut s = Session::new();
    can(&mut s);
    ok(
        &mut s,
        json!({"op":"mark_seam","object":"can","select":{"edges":"border","of":{"tag":"cap"}}}),
    );
    let r = ok(&mut s, json!({"op":"subdivide","object":"can","levels":1}));
    assert!(r.get("warnings").is_none(), "{r}");
    assert_eq!(seams(&mut s)["count"], 64);
    let r = ok(&mut s, json!({"op":"export_glb","objects":["can"]}));
    let b64 = r["glb_base64"].as_str().unwrap().to_string();
    ok(&mut s, json!({"op":"import_gltf","data":b64,"name":"back"}));
    let q = ok(
        &mut s,
        json!({"op":"query","object":"back","include":["seams"]}),
    );
    assert_eq!(q["query"]["seams"]["count"], 64, "{q}");
}

#[cfg(feature = "decimate")]
#[test]
fn rebuilding_ops_warn_when_seams_are_dropped() {
    let mut s = Session::new();
    can(&mut s);
    ok(
        &mut s,
        json!({"op":"mark_seam","object":"can","select":{"edges":"vertical"}}),
    );
    let r = ok(&mut s, json!({"op":"decimate","object":"can","ratio":0.5}));
    let w = r["warnings"].to_string();
    assert!(w.contains("marked UV seams"), "{r}");
}

#[test]
fn pins_hold_through_unwrap_and_relax() {
    let mut s = Session::new();
    can(&mut s);
    let e = err(
        &mut s,
        json!({"op":"uv_pin","object":"can","layer":"uv3","all":true}),
    );
    assert_eq!(e["field"], "layer", "{e}");
    ok(
        &mut s,
        json!({"op":"mark_seam","object":"can","select":{"edges":"border","of":{"tag":"cap"}}}),
    );
    ok(
        &mut s,
        json!({"op":"uv_unwrap","object":"can","method":"seams"}),
    );
    ok(
        &mut s,
        json!({"op":"select","object":"can","select":{"tag":"top"}}),
    );
    let r = ok(&mut s, json!({"op":"uv_pin","object":"can"}));
    assert_eq!(r["pins"]["changed"], 16, "{r}");
    let q = seams(&mut s);
    assert_eq!(q["pinned"], json!({"uv0":16}));
    let before = s.object("can").unwrap().mesh.clone();
    let r = ok(
        &mut s,
        json!({"op":"uv_unwrap","object":"can","method":"seams"}),
    );
    assert_eq!(r["uv"]["pinned_charts"], 1, "{r}");
    let after = s.object("can").unwrap().mesh.clone();
    let (a, b) = (
        before
            .attr(AttrDomain::Corner, "uv0")
            .unwrap()
            .as_vec2()
            .unwrap(),
        after
            .attr(AttrDomain::Corner, "uv0")
            .unwrap()
            .as_vec2()
            .unwrap(),
    );
    let pin = after
        .attr(AttrDomain::Corner, "uv0_pin")
        .unwrap()
        .as_i32()
        .unwrap();
    for f in after.faces() {
        for h in after.face_halfedges(f) {
            if pin[h.index()] != 0 {
                assert_eq!(a[h.index()], b[h.index()]);
            }
        }
    }
    let r = ok(
        &mut s,
        json!({"op":"uv_relax","object":"can","iterations":30}),
    );
    let uv = &r["uv"];
    assert!(
        uv["l2_stretch"].as_f64().unwrap() <= uv["l2_stretch_before"].as_f64().unwrap() + 1e-9,
        "{r}"
    );
    assert_eq!(uv["flipped"], 0);
    assert!(uv["relaxed_islands"].as_u64().unwrap() >= 1);
    let relaxed = s.object("can").unwrap().mesh.clone();
    let c = relaxed
        .attr(AttrDomain::Corner, "uv0")
        .unwrap()
        .as_vec2()
        .unwrap();
    for f in relaxed.faces() {
        for h in relaxed.face_halfedges(f) {
            if pin[h.index()] != 0 {
                assert_eq!(b[h.index()], c[h.index()]);
            }
        }
    }
    let r = ok(
        &mut s,
        json!({"op":"uv_pin","object":"can","all":true,"clear":true}),
    );
    assert_eq!(r["pins"], json!({"changed":16,"total":0}));
    let e = err(
        &mut s,
        json!({"op":"uv_relax","object":"can","iterations":0}),
    );
    assert_eq!(e["field"], "iterations");
    let e = err(
        &mut s,
        json!({"op":"uv_relax","object":"can","layer":"uv1"}),
    );
    assert_eq!(e["field"], "layer");
    ok(
        &mut s,
        json!({"op":"select","object":"can","select":{"none":true}}),
    );
    let e = err(
        &mut s,
        json!({"op":"uv_relax","object":"can","selected_only":true}),
    );
    assert_eq!(e["field"], "selected_only", "{e}");
}

#[test]
fn lightmap_into_uv1() {
    let mut s = Session::new();
    can(&mut s);
    let before = s
        .object("can")
        .unwrap()
        .mesh
        .attr(AttrDomain::Corner, "uv0")
        .unwrap()
        .clone();
    let r = ok(
        &mut s,
        json!({"op":"uv_lightmap","object":"can","resolution":256,"padding":4}),
    );
    let uv = &r["uv"];
    assert_eq!(uv["layer"], "uv1", "{r}");
    assert_eq!(uv["flipped"], 0);
    assert!(
        (uv["padding_px"].as_f64().unwrap() - 4.0).abs() < 1e-3,
        "{r}"
    );
    let m = &s.object("can").unwrap().mesh;
    assert_eq!(m.attr(AttrDomain::Corner, "uv0").unwrap(), &before);
    assert_eq!(crate::uv::measure(m, "uv1").unwrap().overlap, 0.0);
    let r = ok(
        &mut s,
        json!({"op":"uv_lightmap","object":"can","islands":"faces"}),
    );
    assert_eq!(
        r["uv"]["charts"].as_u64().unwrap() as usize,
        s.object("can").unwrap().mesh.num_faces()
    );
    for (cmd, field) in [
        (
            json!({"op":"uv_lightmap","object":"can","resolution":8}),
            "resolution",
        ),
        (
            json!({"op":"uv_lightmap","object":"can","padding":65}),
            "padding",
        ),
        (
            json!({"op":"uv_lightmap","object":"can","padding":64,"resolution":64}),
            "padding",
        ),
        (
            json!({"op":"uv_lightmap","object":"can","layer":"normal"}),
            "layer",
        ),
        (
            json!({"op":"uv_lightmap","object":"can","layer":"uv0"}),
            "layer",
        ),
    ] {
        assert_eq!(err(&mut s, cmd)["field"], field);
    }
}

#[test]
fn stitch_and_align_commands() {
    let mut s = Session::new();
    can(&mut s);
    ok(
        &mut s,
        json!({"op":"mark_seam","object":"can","select":{"edges":"border","of":{"tag":"cap"}}}),
    );
    ok(
        &mut s,
        json!({"op":"uv_unwrap","object":"can","method":"seams"}),
    );
    // Split the tube with two vertical seams, re-unwrap, stitch one back.
    ok(
        &mut s,
        json!({"op":"mark_seam","object":"can","select":{"edges":"vertical"}}),
    );
    let verts = ok(
        &mut s,
        json!({"op":"query","object":"can","include":["seams"],"limit":64}),
    )["query"]["seams"]["edges"]
        .clone();
    ok(
        &mut s,
        json!({"op":"uv_unwrap","object":"can","method":"seams"}),
    );
    let before = seams(&mut s)["count"].as_u64().unwrap();
    assert_eq!(before, 48);
    // One vertical edge: the last seam listed is a vertical one (seams
    // are listed in edge order; rims come first on the primitive).
    let vertical = verts.as_array().unwrap().last().unwrap().clone();
    let r = ok(
        &mut s,
        json!({"op":"uv_stitch","object":"can","edges":[vertical]}),
    );
    assert_eq!(r["uv"]["stitched_edges"], 1, "{r}");
    assert_eq!(r["uv"]["moved_islands"], 1, "{r}");
    assert_eq!(r["uv"]["flipped"], 0, "{r}");
    assert_eq!(r["seams"]["changed"], 1, "{r}");
    assert!(r.get("warnings").is_none(), "{r}");
    assert_eq!(seams(&mut s)["count"], 47);
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(seams(&mut s)["count"], 48);
    let r = ok(&mut s, json!({"op":"uv_align","object":"can"}));
    assert!(r["uv"]["moved_islands"].as_u64().unwrap() >= 1, "{r}");
    let e = err(
        &mut s,
        json!({"op":"uv_align","object":"can","mode":"straighten"}),
    );
    assert_eq!(e["field"], "selected_only", "{e}");
    ok(
        &mut s,
        json!({"op":"select","object":"can","select":{"tag":"top"}}),
    );
    let r = ok(
        &mut s,
        json!({"op":"uv_align","object":"can","mode":"straighten","axis":"v"}),
    );
    assert!(r["uv"]["moved_corners"].as_u64().unwrap() >= 16, "{r}");
    let e = err(
        &mut s,
        json!({"op":"uv_stitch","object":"can","layer":"uv3"}),
    );
    assert_eq!(e["field"], "layer");
}

#[test]
fn seam_drop_warning_tells_removal_from_rebuild() {
    let mut s = Session::new();
    can(&mut s);
    ok(
        &mut s,
        json!({"op":"mark_seam","object":"can","select":{"edges":"border","of":{"tag":"top"}}}),
    );
    // Mirror keeps seams (and their mirror images): no warning about seams.
    let r = ok(&mut s, json!({"op":"mirror","object":"can","axis":"x"}));
    assert!(!r["warnings"].to_string().contains("seam"), "{r}");
    // Deleting the top cap removes its rim's seams with the geometry? The
    // rim edges stay (the tube still uses them) but become boundaries.
    ok(
        &mut s,
        json!({"op":"select","object":"can","select":{"tag":"top"}}),
    );
    let r = ok(&mut s, json!({"op":"delete_faces","object":"can"}));
    let w = r["warnings"].to_string();
    assert!(!w.contains("rebuilt"), "{r}");
}

#[test]
fn texel_measure_equalize_set() {
    let mut s = Session::new();
    can(&mut s);
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"box","size":3}),
    );
    let m = ok(&mut s, json!({"op":"uv_texel","objects":["can","box"]}));
    let t = &m["texel"];
    assert!(t["cv"].as_f64().unwrap() > 0.05, "{m}");
    assert_eq!(s.history().undo, 2, "measure is not an edit");
    let r = ok(
        &mut s,
        json!({"op":"uv_texel","objects":["can","box"],"mode":"equalize"}),
    );
    assert!(r["texel"]["cv"].as_f64().unwrap() < 1e-4, "{r}");
    assert!(r["texel"]["cv_before"].as_f64().unwrap() > 0.05);
    let r = ok(
        &mut s,
        json!({"op":"uv_texel","object":"box","mode":"set","density":256,"resolution":512}),
    );
    assert!(
        (r["texel"]["mean"].as_f64().unwrap() - 256.0).abs() < 0.01,
        "{r}"
    );
    for (cmd, field) in [
        (
            json!({"op":"uv_texel","object":"box","mode":"set"}),
            "density",
        ),
        (
            json!({"op":"uv_texel","object":"box","density":5}),
            "density",
        ),
        (json!({"op":"uv_texel"}), "object"),
        (
            json!({"op":"uv_texel","object":"box","layer":"uv2"}),
            "layer",
        ),
    ] {
        assert_eq!(err(&mut s, cmd)["field"], field);
    }
}

#[test]
fn udim_command() {
    let mut s = Session::new();
    can(&mut s);
    ok(&mut s, json!({"op":"uv_unwrap","object":"can"}));
    let r = ok(&mut s, json!({"op":"uv_udim","object":"can","tiles":2}));
    let t = r["udim"].as_array().unwrap();
    assert_eq!(t.len(), 2, "{r}");
    assert_eq!(t[0]["tile"], 1001);
    assert_eq!(t[1]["tile"], 1002);
    assert_eq!(r["uv"]["flipped"], 0);
    let r = ok(
        &mut s,
        json!({"op":"uv_udim","object":"can","assign":"keep","margin":0.01}),
    );
    assert_eq!(r["udim"].as_array().unwrap().len(), 2, "{r}");
    assert_eq!(
        err(&mut s, json!({"op":"uv_udim","object":"can","tiles":0}))["field"],
        "tiles"
    );
}

#[test]
fn align_and_texel_keep_pins_and_warn() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"box"}),
    );
    // Pin everything: rotate leaves every island, warns.
    ok(&mut s, json!({"op":"uv_pin","object":"box","all":true}));
    let r = ok(&mut s, json!({"op":"uv_align","object":"box"}));
    assert_eq!(r["uv"]["moved_islands"], 0, "{r}");
    assert_eq!(r["uv"]["moved_corners"], 0, "{r}");
    let w = r["warnings"].to_string();
    assert!(w.contains("pinned UVs left unrotated"), "{r}");
    // Straighten: every point is held, nothing moves, warned.
    ok(
        &mut s,
        json!({"op":"select","object":"box","select":{"tag":"top"}}),
    );
    let r = ok(
        &mut s,
        json!({"op":"uv_align","object":"box","mode":"straighten","axis":"u"}),
    );
    assert_eq!(r["uv"]["moved_corners"], 0, "{r}");
    assert!(
        r["warnings"].to_string().contains("pinned UV points kept"),
        "{r}"
    );
    // Texel: pinned islands keep their density, warned.
    let r = ok(
        &mut s,
        json!({"op":"uv_texel","object":"box","mode":"set","density":100.0}),
    );
    assert!(r["warnings"].to_string().contains("pinned UVs left"), "{r}");
    // Unpinned: straighten moves the points onto one u.
    ok(
        &mut s,
        json!({"op":"uv_pin","object":"box","all":true,"clear":true}),
    );
    let r = ok(
        &mut s,
        json!({"op":"uv_align","object":"box","mode":"straighten","axis":"u"}),
    );
    assert!(r["uv"]["moved_corners"].as_u64().unwrap() > 0, "{r}");
    assert!(r.get("warnings").is_none(), "{r}");
}
