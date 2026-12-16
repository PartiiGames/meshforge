//! Command tests for `garment`. Dress forms only.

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
fn tshirt_on_a_dress_form_object_is_welded_tagged_and_drapes() {
    let mut s = Session::new();
    let f = ok(&mut s, json!({"op":"garment","kind":"dress_form"}));
    assert_eq!(f["object"], "dress_form");
    let r = ok(
        &mut s,
        json!({"op":"garment","kind":"tshirt","form":"dress_form","target_vertices":1500}),
    );
    assert_eq!(r["object"], "tshirt");
    assert_eq!(
        r["new_tags"],
        json!(["front", "back", "sleeves", "shoulders"])
    );
    let g = &r["garment"];
    // A complete crossing count leaves `crossings_complete` out (like
    // poke_through's `complete`); an older reply without it reads true,
    // and a capped one says false.
    assert!(g.get("crossings_complete").is_none(), "{g}");
    let info: GarmentInfo = serde_json::from_value(g.clone()).unwrap();
    assert!(info.crossings_complete, "{info:?}");
    let capped = GarmentInfo { crossings_complete: false, ..info };
    assert_eq!(serde_json::to_value(&capped).unwrap()["crossings_complete"], false);
    let n = g["vertices"].as_f64().unwrap();
    assert!((n / 1500.0 - 1.0).abs() < 0.05, "{g}");
    assert!(!g["pins"].as_array().unwrap().is_empty());
    assert!(g["p95_strain"].as_f64().unwrap() < 0.1, "{g}");
    let q = ok(
        &mut s,
        json!({"op":"query","object":"tshirt","include":["counts","validate","tags"]}),
    );
    let q = &q["query"];
    assert_eq!(q["validate"]["valid"], true, "{q}");
    // Hem, two cuffs, the neckline: four open loops, nothing else.
    assert_eq!(q["counts"]["boundary_loops"], 4, "{q}");
    // The same command twice gives the same mesh.
    let mut t = Session::new();
    ok(&mut t, json!({"op":"garment","kind":"dress_form"}));
    let r2 = ok(
        &mut t,
        json!({"op":"garment","kind":"tshirt","form":"dress_form","target_vertices":1500}),
    );
    assert_eq!(r["garment"], r2["garment"]);
    let a = s.preview_buffers("tshirt", false).unwrap();
    let b = t.preview_buffers("tshirt", false).unwrap();
    assert_eq!(a.positions, b.positions);
    // It simulates on the form, pinned at the shoulders.
    let c = ok(
        &mut s,
        json!({"op":"cloth_simulate","object":"tshirt","colliders":["dress_form"],"frames":6,"substeps":8,
               "pin":{"tag":"shoulders"}}),
    );
    assert_eq!(c["cloth"]["penetrations"], 0, "{c}");
    assert!(c["cloth"]["pinned"].as_u64().unwrap() > 0, "{c}");
}

#[test]
fn garment_fields_are_checked() {
    let mut s = Session::new();
    let e = err(&mut s, json!({"op":"garment","kind":"tshirt","chest":0.1}));
    assert_eq!(e["code"], "invalid_argument");
    assert_eq!(e["field"], "chest");
    let e = err(
        &mut s,
        json!({"op":"garment","kind":"dress_form","chest":1.0}),
    );
    assert_eq!(e["field"], "kind");
    let e = err(
        &mut s,
        json!({"op":"garment","kind":"tshirt","form":"nope"}),
    );
    assert_eq!(e["code"], "unknown_object", "{e}");
    let e = err(
        &mut s,
        json!({"op":"garment","kind":"tshirt","target_vertices":100}),
    );
    assert_eq!(e["field"], "target_vertices", "{e}");
    // Over the face budget: refused before any work.
    ok(&mut s, json!({"op":"set_limits","max_faces":1000}));
    let e = err(
        &mut s,
        json!({"op":"garment","kind":"tshirt","target_vertices":6000}),
    );
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(e["field"], "target_vertices", "{e}");
    // A bad size is named as such, even when the mesh would be over budget.
    let e = err(
        &mut s,
        json!({"op":"garment","kind":"tshirt","target_vertices":6000,"chest":0.1}),
    );
    assert_eq!(e["code"], "invalid_argument", "{e}");
    assert_eq!(e["field"], "chest", "{e}");
    let e = err(
        &mut s,
        json!({"op":"garment","kind":"tshirt","target_vertices":6000,"neck_depth":0.01,"back_neck_depth":0.1}),
    );
    assert_eq!(e["field"], "back_neck_depth", "{e}");
}

#[test]
fn a_strained_shirt_comes_with_a_warning() {
    let mut s = Session::new();
    // Sizes that fit the form badly (from the review's fuzz): p95 strain
    // far over 0.1.
    let r = ok(
        &mut s,
        json!({"op":"garment","kind":"tshirt","target_vertices":800,"chest":1.3156567,"length":0.6662842,
               "sleeve_length":0.37263322,"cuff":0.296913,"neck_width":0.3207839,"neck_depth":0.07354381,
               "back_neck_depth":0.072924465,"shoulder_width":0.38240138,"shoulder_drop":0.13654752,
               "armhole_depth":0.21415684,"cap_height":0.037}),
    );
    assert!(r["garment"]["p95_strain"].as_f64().unwrap() > 0.1, "{r}");
    let w = r["warnings"].to_string();
    assert!(w.contains("starts stretched"), "{r}");
    // The default shirt has no warning.
    let r = ok(
        &mut s,
        json!({"op":"garment","kind":"tshirt","target_vertices":800}),
    );
    assert!(!r["warnings"].to_string().contains("stretched"), "{r}");
}

/// A garment carries its pattern as corner UVs (`uv0`, pattern metres),
/// and `export_glb` writes them as `TEXCOORD_0`.
#[test]
fn garment_has_uv0_and_exports_texcoords() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"garment","kind":"dress_form"}));
    ok(&mut s, json!({"op":"garment","kind":"tshirt","form":"dress_form","target_vertices":600}));
    let o = s.objects.iter().find(|o| o.name == "tshirt").unwrap();
    let uv = o.mesh.attr(crate::attr::AttrDomain::Corner, crate::attr::UV0);
    assert!(uv.is_some(), "the tshirt has no uv0");
    let r = ok(&mut s, json!({"op":"export_glb","objects":["tshirt"]}));
    let glb = crate::io::base64::decode(r["glb_base64"].as_str().unwrap()).unwrap();
    assert!(glb.windows(10).any(|w| w == b"TEXCOORD_0"), "no TEXCOORD_0 in the GLB");
}

/// A cap carries its pattern as corner UVs too: one per half-edge slot,
/// every face corner set (pattern metres, inside the drafted panels'
/// extent), and `export_glb` writes them as `TEXCOORD_0`.
#[test]
fn cap_has_uv0_and_exports_texcoords() {
    use crate::attr::{AttrData, AttrDomain, UV0};
    let mut s = Session::new();
    ok(&mut s, json!({"op":"garment","kind":"cap","target_vertices":800}));
    let m = &s.objects[s.require("cap").unwrap()].mesh;
    let Some(AttrData::Vec2(uv)) = m.attr(AttrDomain::Corner, UV0) else {
        panic!("the cap has no uv0")
    };
    assert_eq!(uv.len(), m.halfedge_slots());
    let mut zero = 0;
    for f in m.faces() {
        for h in m.face_halfedges(f) {
            let t = uv[h.index()];
            assert!(t.iter().all(|c| c.is_finite() && c.abs() < 0.5), "{t:?}");
            zero += usize::from(t == [0.0, 0.0]);
        }
    }
    // A corner can sit at the pattern origin; most cannot.
    assert!(zero < 10, "{zero} face corners at [0, 0]");
    // Each face's UV triangle is its flat panel triangle (same edge
    // lengths; faces are made in the sewn triangles' order, panel by panel).
    let c = crate::ops::garment::cap(&crate::ops::garment::CapParams { target_vertices: 800, ..Default::default() }).unwrap();
    let sewn = &c.sewn;
    let mut local = vec![0usize; sewn.panel_triangles.len()];
    let mut corner: std::collections::HashMap<(usize, u32), [f32; 2]> = std::collections::HashMap::new();
    assert_eq!(m.num_faces(), sewn.triangles.len());
    for (i, f) in m.faces().enumerate() {
        let p = sewn.triangle_panel[i] as usize;
        let lt = sewn.panel_triangles[p][local[p]];
        local[p] += 1;
        let tri = sewn.triangles[i];
        let mut uvs = [[0.0f32; 2]; 3];
        for h in m.face_halfedges(f) {
            let v = m.from_vertex(h).raw();
            let k = tri.iter().position(|&u| u == v).expect("face corner on its triangle");
            uvs[k] = uv[h.index()];
            corner.insert((i, v), uv[h.index()]);
        }
        for k in 0..3 {
            let (a, b) = (lt[k] as usize, lt[(k + 1) % 3] as usize);
            let (fa, fb) = (sewn.panel_points[p][a], sewn.panel_points[p][b]);
            let flat = ((fa[0] - fb[0]).powi(2) + (fa[1] - fb[1]).powi(2)).sqrt();
            let (ua, ub) = (uvs[k], uvs[(k + 1) % 3]);
            let got = (((ua[0] - ub[0]).powi(2) + (ua[1] - ub[1]).powi(2)) as f64).sqrt();
            assert!((got - flat).abs() < 1e-5, "face {i} edge {k}: uv {got} flat {flat}");
        }
    }
    // The seams split the UVs: a vertex on a seam has a different UV in
    // the faces on either side.
    let mut per_vertex: std::collections::HashMap<u32, Vec<[f32; 2]>> = std::collections::HashMap::new();
    for ((_, v), t) in &corner {
        per_vertex.entry(*v).or_default().push(*t);
    }
    let split = per_vertex
        .values()
        .filter(|ts| ts.iter().any(|t| (t[0] - ts[0][0]).abs() + (t[1] - ts[0][1]).abs() > 1e-4))
        .count();
    assert!(split > 0, "no seam vertex has two UVs");
    let r = ok(&mut s, json!({"op":"export_glb","objects":["cap"]}));
    let glb = crate::io::base64::decode(r["glb_base64"].as_str().unwrap()).unwrap();
    assert!(glb.windows(10).any(|w| w == b"TEXCOORD_0"), "no TEXCOORD_0 in the GLB");
}

#[test]
fn cap_is_sewn_blocked_tagged_measured_and_simulates() {
    let mut s = Session::new();
    let r = ok(&mut s, json!({"op":"garment","kind":"cap","target_vertices":1200}));
    assert_eq!(r["object"], "cap");
    assert_eq!(
        r["new_tags"],
        json!(["front", "crown", "band", "panel:front_l", "panel:front_r", "panel:side_r", "panel:back_r", "panel:back_l", "panel:side_l"])
    );
    let g = &r["garment"];
    assert_eq!(g["kind"], "cap");
    assert_eq!(g["panels"].as_array().unwrap().len(), 6);
    let c = &g["cap"];
    let circ = c["circumference"].as_f64().unwrap();
    assert!((circ / 0.58 - 1.0).abs() < 0.01, "{c}");
    assert!((c["crown_height"].as_f64().unwrap() / 0.115 - 1.0).abs() < 0.03, "{c}");
    assert_eq!(c["seams"].as_array().unwrap().len(), 6);
    assert_eq!(c["cut_lines"].as_array().unwrap().len(), 6);
    // The shape measures are in the reply, in range.
    let back = c["back_head_contact"].as_f64().unwrap();
    assert!(back > 0.0 && back <= 1.0, "{c}");
    let comp = c["p95_compression"].as_f64().unwrap();
    assert!(comp > 0.0 && comp < 0.3, "{c}");
    let turn = c["seam_turn_max"].as_f64().unwrap();
    assert!(turn > 0.0 && turn < 90.0, "{c}");
    let (on, off) = (c["roughness_seam"].as_f64().unwrap(), c["roughness_off_seam"].as_f64().unwrap());
    assert!(on > 0.0 && on < 0.002 && off > 0.0 && off < 0.002, "{c}");
    assert_eq!(g["waist_inset"], 0.0, "{g}");
    // Size against the pattern: the band within 0.5 % (pinned); the seams
    // are not yet (sewn several % short: the crown's compression).
    let band = c["band_stretch"].as_f64().unwrap();
    assert!(band.abs() < 0.005, "{c}");
    let seam = c["seam_stretch"].as_f64().unwrap();
    assert!(seam < 0.0 && seam > -0.15, "{c}");
    let q = ok(&mut s, json!({"op":"query","object":"cap","include":["counts","validate"]}));
    let q = &q["query"];
    assert_eq!(q["validate"]["valid"], true, "{q}");
    assert_eq!(q["counts"]["boundary_loops"], 1, "{q}");
    // It simulates from its blocked shape, the band pinned.
    let c = ok(
        &mut s,
        json!({"op":"cloth_simulate","object":"cap","pin":{"tag":"band"},"preset":"twill","frames":6,
               "gravity":[0,-9.81,0],"substeps":8}),
    );
    assert!(c["cloth"]["max_strain"].as_f64().unwrap() < 0.1, "{c}");
}

#[test]
fn custom_cap_pattern_and_cap_errors() {
    let mut s = Session::new();
    // The two-panel crown of docs/command-api.md.
    let side = |n: &str| {
        json!({"name":n,"edges":[
            {"name":"band","points":[[-0.145,0],[0.145,0]]},
            {"name":"right","points":[[0.145,0],[0.13,0.06],[0.08,0.12],[0,0.16]]},
            {"name":"left","points":[[0,0.16],[-0.08,0.12],[-0.13,0.06],[-0.145,0]]}]})
    };
    let pattern = json!({"panels":[side("front"), side("back")],
        "seams":[{"a":["front","right"],"b":["back","left"]},{"a":["back","right"],"b":["front","left"]}],
        "front":["front"]});
    let r = ok(&mut s, json!({"op":"garment","kind":"cap","target_vertices":800,"pattern":pattern}));
    let c = &r["garment"]["cap"];
    assert!((c["pattern_circumference"].as_f64().unwrap() - 0.58).abs() < 1e-6, "{c}");
    for sm in c["seams"].as_array().unwrap() {
        let (a, b) = (sm["flat_a"].as_f64().unwrap(), sm["sewn"].as_f64().unwrap());
        // Two half-dome panels are far from a dome's gores: their seams
        // gather, and the smoothed crown holds them 19-25 % short (the cap
        // warns of it).
        assert!(b / a < 1.01 && b / a > 0.7, "{sm}");
    }
    // Matched seams: no seam warning (only the compression one).
    let ws = r["warnings"].as_array().cloned().unwrap_or_default();
    assert!(ws.iter().all(|w| !w.as_str().unwrap().contains("% apart")), "{r}");
    assert!(ws.iter().any(|w| w.as_str().unwrap().contains("shorter than its pattern")), "{r}");
    let bad = |s: &mut Session, cmd: Value, field: &str| {
        let e = err(s, cmd);
        assert_eq!(e["field"], field, "{e}");
    };
    // A back panel 5 % taller: its seams about 3 % longer than the front's.
    // Sewn (eased) with a warning naming each seam and both lengths;
    // refused with strict_seams.
    let mut tall = pattern.clone();
    for e in tall["panels"][1]["edges"].as_array_mut().unwrap() {
        for q in e["points"].as_array_mut().unwrap() {
            q[1] = json!(q[1].as_f64().unwrap() * 1.05);
        }
    }
    let r = ok(&mut s, json!({"op":"garment","kind":"cap","target_vertices":800,"pattern":tall}));
    let w: Vec<&str> = r["warnings"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).filter(|w| w.contains("% apart")).collect();
    assert_eq!(w.len(), 2, "{w:?}");
    assert!(w[0].contains("front.right+back.left") && w[0].contains(" vs ") && w[0].contains("% apart"), "{w:?}");
    let pct: f64 = w[0].split('(').nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
    assert!(pct > 2.0 && pct < 4.0, "{w:?}");
    let e = err(&mut s, json!({"op":"garment","kind":"cap","target_vertices":800,"pattern":tall,"strict_seams":true}));
    assert_eq!(e["field"], "strict_seams", "{e}");
    assert!(e.to_string().contains("front.right+back.left"), "{e}");
    // strict_seams on matched seams sews as before.
    ok(&mut s, json!({"op":"garment","kind":"cap","target_vertices":800,"pattern":pattern,"strict_seams":true}));
    bad(&mut s, json!({"op":"garment","kind":"tshirt","strict_seams":true}), "kind");
    bad(&mut s, json!({"op":"garment","kind":"cap","panel_count":4}), "panel_count");
    bad(&mut s, json!({"op":"garment","kind":"cap","circumference":2.0}), "circumference");
    bad(&mut s, json!({"op":"garment","kind":"cap","chest":1.0}), "kind");
    bad(&mut s, json!({"op":"garment","kind":"cap","arms":true}), "kind");
    bad(&mut s, json!({"op":"garment","kind":"cap","fit":"slim"}), "kind");
    bad(&mut s, json!({"op":"garment","kind":"dress_form","crown_height":0.1}), "kind");
    bad(&mut s, json!({"op":"garment","kind":"dress_form","fit":"slim"}), "kind");
    bad(&mut s, json!({"op":"garment","kind":"cap","form":"x"}), "kind");
    bad(&mut s, json!({"op":"garment","kind":"dress_form","target_vertices":800}), "kind");
    bad(&mut s, json!({"op":"garment","kind":"dress_form","form":"x"}), "kind");
    bad(&mut s, json!({"op":"garment","kind":"tshirt","pattern":{"panels":[],"seams":[]}}), "kind");
    bad(&mut s, json!({"op":"garment","kind":"tshirt","crown_height":0.1}), "kind");
    bad(&mut s, json!({"op":"garment","kind":"dress_form","structured":false}), "kind");
    bad(&mut s, json!({"op":"garment","kind":"cap","pattern":pattern,"panel_count":5}), "pattern");
    bad(&mut s, json!({"op":"garment","kind":"cap","pattern":{"panels":[]}}), "pattern");
    let mut p2 = pattern.clone();
    p2["seams"][0]["a"][1] = json!("nope");
    bad(&mut s, json!({"op":"garment","kind":"cap","pattern":p2}), "pattern");
    // An outline that does not close (the back's left edge stops short of
    // its band's start): `pattern`, naming the panel, also through the
    // seam check.
    let mut open = pattern.clone();
    open["panels"][1]["edges"][2]["points"][3] = json!([-0.14, 0.0]);
    for strict in [false, true] {
        let e = err(&mut s, json!({"op":"garment","kind":"cap","pattern":open,"strict_seams":strict}));
        assert_eq!(e["field"], "pattern", "{e}");
        assert_eq!(e["code"], "invalid_argument", "{e}");
        assert!(e.to_string().contains("back"), "{e}");
    }
    // An edge in two seams.
    let mut twice = pattern.clone();
    twice["seams"][1]["b"] = json!(["back", "left"]);
    let e = err(&mut s, json!({"op":"garment","kind":"cap","pattern":twice}));
    assert_eq!(e["field"], "pattern", "{e}");
    assert!(e.to_string().contains("two seams") && e.to_string().contains("left"), "{e}");
    // More seams than pairs of edges; a point past 1 m.
    let mut many = pattern.clone();
    for _ in 0..3 {
        many["seams"].as_array_mut().unwrap().push(json!({"a":["front","band"],"b":["back","band"]}));
    }
    bad(&mut s, json!({"op":"garment","kind":"cap","pattern":many}), "pattern");
    let mut far = pattern.clone();
    far["panels"][0]["edges"][0]["points"][0] = json!([-1.5, 0.0]);
    bad(&mut s, json!({"op":"garment","kind":"cap","pattern":far}), "pattern");
    // Unsewn sides: the band would not be one loop of band edges only, but
    // a single panel sewn to nothing is a second loop.
    let mut p3 = pattern.clone();
    p3["panels"].as_array_mut().unwrap().push(side("extra"));
    let e = err(&mut s, json!({"op":"garment","kind":"cap","pattern":p3}));
    assert_eq!(e["code"], "invalid_argument", "{e}");
    assert_eq!(e["field"], "pattern", "{e}");
    assert!(e.to_string().contains("one loop"), "{e}");
    assert!(e.to_string().contains("extra"), "the panel is named: {e}");
}

/// The cap in `web/test/wasm-session.test.mjs` (`CAP_POS_FNV`): its vertex
/// positions must hash the same natively and in wasm (the shaping runs in
/// `f64` in a fixed order with `libm` trigonometry; the solver is
/// deterministic). Re-pin both together.
#[test]
fn cap_positions_hash_is_pinned() {
    let mut s = Session::new();
    for (name, structured) in [("cap", true), ("soft", false)] {
        let r = run(&mut s, json!({"op":"garment","kind":"cap","name":name,"target_vertices":800,"structured":structured}));
        assert_eq!(r["ok"], true, "{r}");
    }
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for o in &s.objects {
        for v in o.mesh.vertices() {
            for x in o.mesh.position(v) {
                for b in x.to_bits().to_le_bytes() {
                    h ^= b as u64;
                    h = h.wrapping_mul(0x100_0000_01b3);
                }
            }
        }
    }
    if std::env::var_os("MESHFORGE_PRINT_HASHES").is_some() {
        println!("CAP_POS_FNV {h:x}");
    }
    assert_eq!(format!("{h:x}"), CAP_POS_FNV);
}

// Re-pinned when the cap came to settle at its pattern's rest
// (Cap::cloth_rest); also pinned in web/test/wasm-session.test.mjs.
const CAP_POS_FNV: &str = "3dcf32f7a5e828db";

#[test]
fn dress_form_arms_are_optional_and_only_for_the_form() {
    let mut s = Session::new();
    let with = ok(
        &mut s,
        json!({"op":"garment","kind":"dress_form","name":"a"}),
    );
    let without = ok(
        &mut s,
        json!({"op":"garment","kind":"dress_form","name":"b","arms":false}),
    );
    let faces = |s: &Session, n: &str| s.objects[s.require(n).unwrap()].mesh.num_faces();
    assert_eq!(
        faces(&s, "a"),
        crate::ops::garment::dress_form_with_arms(48).1.len(),
        "{with}"
    );
    assert_eq!(
        faces(&s, "b"),
        crate::ops::garment::dress_form(48).1.len(),
        "{without}"
    );
    let e = err(
        &mut s,
        json!({"op":"garment","kind":"tshirt","arms":true,"target_vertices":800}),
    );
    assert_eq!(e["field"], "arms", "{e}");
    // A shirt on the armless form still sews (sleeves 40 degrees down).
    ok(
        &mut s,
        json!({"op":"garment","kind":"tshirt","form":"b","target_vertices":800}),
    );
}

#[test]
fn cap_band_shape_oval_and_curve() {
    let mut s = Session::new();
    let r = run(&mut s, json!({"op":"garment","kind":"cap","name":"oval","target_vertices":800,"circumference":0.6449,"band_shape":{"oval":[0.095,0.11]}}));
    assert_eq!(r["ok"], true, "{r}");
    let cap = &r["result"]["garment"]["cap"];
    let scale = cap["band_scale"].as_f64().unwrap();
    assert!((scale - 1.0).abs() < 5e-3, "{cap}");
    let o = &s.objects[0];
    let (mut wx, mut wz) = (0.0f32, 0.0f32);
    for v in o.mesh.vertices() {
        let q = o.mesh.position(v);
        if q[1].abs() < 1e-6 {
            wx = wx.max(q[0].abs());
            wz = wz.max(q[2].abs());
        }
    }
    assert!((wx - 0.095).abs() < 2e-3 && (wz - 0.11).abs() < 2e-3, "{wx} {wz}");
    // A closed curve (here a rounded square), and no band_scale when round.
    let curve: Vec<[f64; 2]> = (0..64)
        .map(|k| {
            let t = std::f64::consts::TAU * k as f64 / 64.0;
            let (c, sn) = (t.cos(), t.sin());
            let rr = 0.1 / (c.abs().powi(4) + sn.abs().powi(4)).powf(0.25);
            [rr * sn, rr * c]
        })
        .collect();
    let r = run(&mut s, json!({"op":"garment","kind":"cap","name":"sq","target_vertices":800,"band_shape":{"curve":curve}}));
    assert_eq!(r["ok"], true, "{r}");
    let r = run(&mut s, json!({"op":"garment","kind":"cap","name":"round","target_vertices":800}));
    assert!(r["result"]["garment"]["cap"].get("band_scale").is_none(), "{r}");
    for bad in [
        json!({"oval":[0.095]}),
        json!({"oval":[0.0, 0.1]}),
        json!({"oval":[0.05, 0.3]}),
        json!({"square":1}),
        json!({"oval":[0.1,0.1],"curve":[]}),
        json!({"curve":[[1.0,0.0],[1.1,0.0],[1.1,0.1],[1.0,0.1],[1.05,0.05],[1.02,0.02],[1.03,0.01],[1.01,0.01]]}),
    ] {
        let e = err(&mut s, json!({"op":"garment","kind":"cap","target_vertices":800,"band_shape":bad}));
        assert_eq!(e["code"], "invalid_argument", "{e}");
        assert_eq!(e["field"], "band_shape", "{e}");
    }
    let e = err(&mut s, json!({"op":"garment","kind":"tshirt","band_shape":{"oval":[0.1,0.1]}}));
    assert_eq!(e["code"], "invalid_argument", "{e}");
}

/// Per-panel tags and the pattern's edges as welded vertex ids: a region
/// on one panel in cloth_simulate, and the band edges are the pins.
#[test]
fn cap_tags_panels_and_lists_edges() {
    let mut s = Session::new();
    let r = ok(&mut s, json!({"op":"garment","kind":"cap","name":"cap","target_vertices":800}));
    let g = &r["garment"];
    let panels: Vec<String> = g["panels"].as_array().unwrap().iter().map(|p| p.as_str().unwrap().to_string()).collect();
    let m = &s.objects[0].mesh;
    let nf = m.num_faces();
    let mut covered = vec![0u32; nf];
    for p in &panels {
        let mask = super::tags::mask(m, &format!("panel:{p}")).unwrap_or_else(|| panic!("no panel:{p} tag"));
        for (f, on) in mask.iter().enumerate() {
            covered[f] += *on as u32;
        }
    }
    assert!(covered.iter().all(|&c| c == 1), "each face is on exactly one panel");
    let edges = g["edges"].as_object().unwrap();
    let pins: std::collections::HashSet<u64> = g["pins"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
    let nv = g["vertices"].as_u64().unwrap();
    let mut on_band = 0;
    for (name, ids) in edges {
        let ids: Vec<u64> = ids.as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
        assert!(ids.len() >= 2 && ids.iter().all(|&v| v < nv), "{name}");
        assert!(panels.iter().any(|p| name.starts_with(&format!("{p}."))), "{name}");
        if ids.iter().all(|v| pins.contains(v)) {
            on_band += 1;
        }
    }
    // Six panels of three edges (left, right, band): every band edge's
    // vertices are pins.
    assert_eq!(edges.len(), 18, "{:?}", edges.keys().collect::<Vec<_>>());
    assert_eq!(on_band, 6);
    // A region on one panel.
    let r = run(
        &mut s,
        json!({"op":"cloth_simulate","object":"cap","frames":2,"pin":{"tag":"band"},"regions":[{"select":{"tag":"panel:back_l"},"bend_scale":5.0}]}),
    );
    assert_eq!(r["ok"], true, "{r}");
}

/// A pattern's `band` names its band edges: an unknown one, a sewn one
/// and a band that does not chain are refused on `pattern`.
#[test]
fn cap_pattern_band_is_checked() {
    let mut s = Session::new();
    // Two triangles sewn on one side: their other edges are a loop.
    let pat = |band: Value| {
        json!({"panels":[
            {"name":"a","edges":[{"name":"bottom","points":[[-0.15,0.0],[0.15,0.0]]},{"name":"side","points":[[0.15,0.0],[0.0,0.12]]},{"name":"back","points":[[0.0,0.12],[-0.15,0.0]]}]},
            {"name":"b","edges":[{"name":"bottom","points":[[-0.15,0.0],[0.15,0.0]]},{"name":"side","points":[[0.15,0.0],[0.0,0.12]]},{"name":"back","points":[[0.0,0.12],[-0.15,0.0]]}]}],
            "seams":[{"a":["a","side"],"b":["b","back"]},{"a":["b","side"],"b":["a","back"]}],
            "band": band})
    };
    for (band, why) in [
        (json!([["a","top"]]), "edge top of panel a"),
        (json!([["a","side"]]), "is sewn"),
        (json!([["a","bottom"],["a","bottom"]]), "named twice"),
    ] {
        let e = err(&mut s, json!({"op":"garment","kind":"cap","target_vertices":800,"pattern":pat(band)}));
        assert_eq!(e["field"], "pattern", "{e}");
        assert!(e["message"].as_str().unwrap().contains(why), "{e}");
    }
    // A '.' in a name would make garment.edges keys collide.
    let mut dotted = pat(json!([]));
    dotted["panels"][0]["name"] = json!("a.x");
    dotted["seams"] = json!([]);
    let e = err(&mut s, json!({"op":"garment","kind":"cap","target_vertices":800,"pattern":dotted}));
    assert!(e["field"] == "pattern" && e["message"].as_str().unwrap().contains("'.'"), "{e}");
    let mut dotted = pat(json!([]));
    dotted["panels"][1]["edges"][0]["name"] = json!("bottom.l");
    let e = err(&mut s, json!({"op":"garment","kind":"cap","target_vertices":800,"pattern":dotted}));
    assert!(e["field"] == "pattern" && e["message"].as_str().unwrap().contains("'.'"), "{e}");
    // Both bottoms: the band loop, as without `band`.
    let r = run(&mut s, json!({"op":"garment","kind":"cap","name":"c","target_vertices":800,"pattern":pat(json!([["a","bottom"],["b","bottom"]]))}));
    assert_eq!(r["ok"], true, "{r}");
}
