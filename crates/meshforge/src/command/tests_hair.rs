//! `hair_generate` / `hair_interpolate` through the command API (fur on a
//! sphere and a box: no characters).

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

fn ball() -> Session {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","radius":0.5,"segments":32,"rings":16}),
    );
    s
}

#[test]
fn generate_and_interpolate_report_hair() {
    let mut s = ball();
    let r = ok(
        &mut s,
        json!({"op":"hair_generate","object":"ball","name":"guides","count":200,"length":0.1,"points":6,"seed":3}),
    );
    assert_eq!(r["created_objects"], json!(["guides"]));
    assert_eq!(r["hair"]["kind"], "guides");
    assert_eq!(r["hair"]["strands"], 200);
    assert_eq!(r["hair"]["points"], 1200);
    assert_eq!(r["hair"]["points_per_strand"], 6);
    assert_eq!(r["hair"]["surface"], "ball");
    let len = r["hair"]["length"].as_array().unwrap();
    assert!((len[2].as_f64().unwrap() - 0.1).abs() < 1e-5, "{r}");
    let bb = &r["stats"]["bbox"];
    assert!(bb["max"][1].as_f64().unwrap() > 0.59, "{r}");

    let r = ok(&mut s, json!({"op":"hair_interpolate","object":"guides","count":5000}));
    assert_eq!(r["created_objects"], json!(["guides_children"]));
    assert_eq!(r["hair"]["kind"], "children");
    assert_eq!(r["hair"]["guides"], "guides");
    assert_eq!(r["hair"]["strands"], 5000);
    assert_eq!(r["hair"]["points_per_strand"], 6);

    // Default count: 10 per guide; query shows the summary.
    let r = ok(&mut s, json!({"op":"hair_interpolate","object":"guides","name":"more"}));
    assert_eq!(r["hair"]["strands"], 2000);
    let q = ok(&mut s, json!({"op":"query","object":"more"}));
    assert_eq!(q["hair"]["strands"], 2000, "{q}");
    let q = ok(&mut s, json!({"op":"query","include":["bbox","counts"]}));
    let rows = q["query"]["scene"].as_array().unwrap();
    assert_eq!(rows[1]["strands"], 200, "{q}");
    let q = ok(&mut s, json!({"op":"query","include":["objects"]}));
    assert_eq!(q["query"]["objects"][2]["strands"], 5000, "{q}");
}

#[test]
fn deterministic_undo_and_checkpoints() {
    let mut a = ball();
    let mut b = ball();
    let cmd = json!({"op":"hair_generate","object":"ball","name":"h","density":2000,"seed":9,"length_random":0.5});
    ok(&mut a, cmd.clone());
    ok(&mut b, cmd);
    assert_eq!(
        a.object("h").unwrap().hair.as_ref().unwrap().curves,
        b.object("h").unwrap().hair.as_ref().unwrap().curves
    );
    // density 2000 on a sphere of area ~3.13 (tessellated): ~6270.
    let n = a.object("h").unwrap().hair.as_ref().unwrap().curves.len();
    assert!((6000..6400).contains(&n), "{n}");
    ok(&mut a, json!({"op":"checkpoint","name":"c"}));
    ok(&mut a, json!({"op":"delete_object","object":"h"}));
    assert!(a.object("h").is_none());
    ok(&mut a, json!({"op":"undo"}));
    assert!(a.object("h").is_some());
    ok(&mut a, json!({"op":"rename_object","object":"h","name":"fur"}));
    ok(&mut a, json!({"op":"restore","name":"c"}));
    assert!(a.object("h").is_some() && a.object("fur").is_none());
}

#[test]
fn masks_tags_selection_and_vertex_groups() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"box"}));
    // Tag: only the top face.
    let r = ok(
        &mut s,
        json!({"op":"hair_generate","object":"box","name":"top","count":500,"tag":"top"}),
    );
    assert_eq!(r["hair"]["strands"], 500);
    let h = s.object("top").unwrap().hair.clone().unwrap();
    for i in 0..h.curves.len() {
        let st = h.curves.strand(i);
        assert!((st[0][1] - 0.5).abs() < 1e-6 && st[st.len() - 1][1] > 0.59);
    }
    // Explicit faces and the selection agree.
    let top_face = h.curves.roots[0].face;
    ok(&mut s, json!({"op":"hair_generate","object":"box","name":"f","count":50,"faces":[top_face]}));
    ok(
        &mut s,
        json!({"op":"select","object":"box","select":{"faces_facing":[0,1,0]}}),
    );
    ok(&mut s, json!({"op":"hair_generate","object":"box","name":"sel","count":50,"selected":true}));
    for n in ["f", "sel"] {
        let h = s.object(n).unwrap().hair.clone().unwrap();
        assert!(h.curves.roots.iter().all(|r| r.face == top_face), "{n}");
    }
    // Tag and faces intersect: top AND a side face leaves nothing.
    let e = err(
        &mut s,
        json!({"op":"hair_generate","object":"box","count":5,"tag":"bottom","faces":[top_face]}),
    );
    assert_eq!(e["code"], "invalid_argument", "{e}");
    assert_eq!(e["field"], "faces");
    // Vertex group: a vertex float layer.
    {
        let i = s.find("box").unwrap();
        let o = s.obj_mut(i);
        let w: Vec<f32> = o.mesh.positions().iter().map(|p| if p[0] > 0.0 { 1.0 } else { 0.0 }).collect();
        o.mesh.set_attr(crate::AttrDomain::Vertex, "fuzz", crate::AttrData::F32(w)).unwrap();
    }
    ok(&mut s, json!({"op":"hair_generate","object":"box","name":"vg","count":300,"vertex_group":"fuzz"}));
    let e = err(&mut s, json!({"op":"hair_generate","object":"box","vertex_group":"nope"}));
    assert_eq!(e["field"], "vertex_group");
    assert!(e["valid_range"].as_str().unwrap().contains("fuzz"), "{e}");
}

#[test]
fn hair_objects_refuse_mesh_ops_and_bad_args() {
    let mut s = ball();
    ok(&mut s, json!({"op":"hair_generate","object":"ball","name":"g","count":20}));
    for cmd in [
        json!({"op":"extrude","object":"g","distance":0.1}),
        json!({"op":"transform","object":"g","translate":[1,0,0]}),
        json!({"op":"duplicate","object":"g"}),
        json!({"op":"join","objects":["ball","g"]}),
        json!({"op":"hair_generate","object":"g"}),
        json!({"op":"hair_interpolate","object":"ball"}),
        json!({"op":"hair_generate","object":"ball","count":5,"density":3}),
        json!({"op":"hair_generate","object":"ball","points":1}),
        json!({"op":"hair_generate","object":"ball","length":0}),
        json!({"op":"hair_generate","object":"ball","length_random":2}),
        json!({"op":"hair_generate","object":"ball","min_distance":-1}),
        json!({"op":"hair_generate","object":"ball","radius":-1}),
        json!({"op":"hair_interpolate","object":"g","guides":0}),
        json!({"op":"query","object":"g","include":["faces"]}),
    ] {
        let e = err(&mut s, cmd.clone());
        assert_eq!(e["code"], "invalid_argument", "{cmd} -> {e}");
    }
    let e = err(&mut s, json!({"op":"hair_generate","object":"ball","name":"g"}));
    assert_eq!(e["code"], "object_exists");
    let e = err(&mut s, json!({"op":"hair_generate","object":"ball","selected":true}));
    assert_eq!(e["code"], "empty_selection");
    // The surface was deleted: interpolate says so.
    ok(&mut s, json!({"op":"delete_object","object":"ball"}));
    let e = err(&mut s, json!({"op":"hair_interpolate","object":"g"}));
    assert!(e["message"].as_str().unwrap().contains("no longer exists"), "{e}");
}

#[test]
fn hair_budget_is_checked_before_work() {
    let mut s = ball();
    let e = err(
        &mut s,
        json!({"op":"hair_generate","object":"ball","count":4000000,"points":16}),
    );
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(e["limit_kind"], "hair_points");
    assert_eq!(e["field"], "count");
    let e = err(
        &mut s,
        json!({"op":"hair_generate","object":"ball","density":1e12}),
    );
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(e["field"], "density");
    assert!(s.object("hair").is_none());
    // Coordinates past 1e9 are refused like any object.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"far","center":[9.5e8,0,0]}),
    );
    let e = err(&mut s, json!({"op":"hair_generate","object":"far","length":1e8,"count":200}));
    assert_eq!(e["field"], "result", "{e}");
}

#[test]
fn export_writes_lines_with_radius_and_colour() {
    let mut s = ball();
    ok(
        &mut s,
        json!({"op":"hair_generate","object":"ball","name":"g","count":10,"points":4,"radius":0.002,"tip_radius":0.001}),
    );
    {
        let i = s.find("g").unwrap();
        let o = s.obj_mut(i);
        let h = std::sync::Arc::make_mut(o.hair.as_mut().unwrap());
        h.curves.melanin = vec![0.9; 10];
    }
    let r = ok(&mut s, json!({"op":"export_glb"}));
    assert_eq!(r["stats"]["line_segments"], 30, "{r}");
    let glb = crate::io::base64::decode(r["glb_base64"].as_str().unwrap()).unwrap();
    let jlen = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let doc: Value = serde_json::from_slice(&glb[20..20 + jlen]).unwrap();
    let nodes = doc["nodes"].as_array().unwrap();
    let hair = nodes.iter().find(|n| n["name"] == "g").unwrap();
    assert_eq!(hair["extras"]["meshforge_curves"]["curves"], 10);
    assert_eq!(hair["extras"]["meshforge_curves"]["points_per_curve"], 4);
    let mesh = &doc["meshes"][hair["mesh"].as_u64().unwrap() as usize];
    let prim = &mesh["primitives"][0];
    assert_eq!(prim["mode"], 1);
    for a in ["POSITION", "_RADIUS", "_MELANIN", "COLOR_0"] {
        assert!(prim["attributes"].get(a).is_some(), "{a}: {prim}");
    }
    assert!(prim["attributes"].get("_MELANIN_REDNESS").is_none());
    let idx = &doc["accessors"][prim["indices"].as_u64().unwrap() as usize];
    assert_eq!(idx["count"], 60);
    // Hair alone exports too; the ball mesh is still a triangle primitive.
    ok(&mut s, json!({"op":"export_glb","objects":["g"]}));
    let ball = nodes.iter().find(|n| n["name"] == "ball").unwrap();
    assert_eq!(doc["meshes"][ball["mesh"].as_u64().unwrap() as usize]["primitives"][0]["mode"], 4);
}

#[test]
fn interpolate_blends_widths_and_overrides() {
    let mut s = ball();
    ok(
        &mut s,
        json!({"op":"hair_generate","object":"ball","name":"g","count":50,"radius":0.003,"tip_radius":0.001}),
    );
    ok(&mut s, json!({"op":"hair_interpolate","object":"g","name":"c","count":100}));
    let c = s.object("c").unwrap().hair.clone().unwrap();
    assert!(c.curves.width.iter().all(|w| (w[0] - 0.003).abs() < 1e-6 && (w[1] - 0.001).abs() < 1e-6));
    ok(&mut s, json!({"op":"hair_interpolate","object":"g","name":"d","count":100,"tip_radius":0}));
    let d = s.object("d").unwrap().hair.clone().unwrap();
    assert!(d.curves.width.iter().all(|w| (w[0] - 0.003).abs() < 1e-6 && w[1] == 0.0));
}

// ---- grooming (slice 2) ----

fn furry() -> Session {
    let mut s = ball();
    ok(
        &mut s,
        json!({"op":"hair_generate","object":"ball","name":"g","count":100,"length":0.1,"points":8,"seed":1}),
    );
    ok(&mut s, json!({"op":"hair_interpolate","object":"g","name":"c","count":2000}));
    s
}

fn curves(s: &Session, n: &str) -> crate::strands::Curves {
    s.object(n).unwrap().hair.as_ref().unwrap().curves.clone()
}

#[test]
fn trim_then_undo() {
    let mut s = furry();
    let before = curves(&s, "c");
    let r = ok(&mut s, json!({"op":"hair_trim","object":"c","length":0.04}));
    assert_eq!(r["changed_objects"], json!(["c"]));
    let len = r["hair"]["length"].as_array().unwrap();
    assert!((len[0].as_f64().unwrap() - 0.04).abs() < 1e-5 && (len[2].as_f64().unwrap() - 0.04).abs() < 1e-5, "{r}");
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(curves(&s, "c"), before);
    // Factor with random, and a mask: only the top half (vertex group on y).
    {
        let i = s.find("ball").unwrap();
        let o = s.obj_mut(i);
        let w: Vec<f32> = o.mesh.positions().iter().map(|p| if p[1] > 0.0 { 1.0 } else { 0.0 }).collect();
        o.mesh.set_attr(crate::AttrDomain::Vertex, "top", crate::AttrData::F32(w)).unwrap();
    }
    ok(&mut s, json!({"op":"hair_trim","object":"c","factor":0.5,"vertex_group":"top"}));
    let c = curves(&s, "c");
    for i in 0..c.len() {
        let y = c.strand(i)[0][1];
        let l = c.strand_length(i);
        if y < -0.1 {
            assert!((l - 0.1).abs() < 1e-5, "bottom strand {i} changed: {l}");
        }
        if y > 0.1 {
            assert!((l - 0.05).abs() < 1e-5, "top strand {i}: {l}");
        }
    }
    let e = err(&mut s, json!({"op":"hair_trim","object":"c","length":0.1,"factor":2}));
    assert_eq!(e["code"], "invalid_argument");
}

#[test]
fn shape_ops_run_and_keep_roots() {
    let mut s = furry();
    let roots: Vec<_> = {
        let c = curves(&s, "c");
        (0..c.len()).map(|i| c.strand(i)[0]).collect()
    };
    for cmd in [
        json!({"op":"hair_frizz","object":"c","distance":0.02,"seed":3}),
        json!({"op":"hair_curl","object":"c","radius":0.005,"frequency":30}),
        json!({"op":"hair_smooth","object":"c","iterations":5}),
        json!({"op":"hair_straighten","object":"c","amount":0.5}),
        json!({"op":"hair_clump","object":"c","factor":0.8}),
        json!({"op":"hair_clump","object":"g","guide_distance":0.3}),
        json!({"op":"hair_comb","object":"c","direction":[0,-1,0],"amount":0.7}),
    ] {
        ok(&mut s, cmd.clone());
        let c = curves(&s, "c");
        c.validate().unwrap();
        for (i, r) in roots.iter().enumerate() {
            assert_eq!(c.strand(i)[0], *r, "{cmd}: root {i} moved");
        }
    }
    // Comb keeps lengths exactly (up to rounding).
    let c = curves(&s, "c");
    let before: Vec<f32> = (0..c.len()).map(|i| c.strand_length(i)).collect();
    ok(&mut s, json!({"op":"hair_comb","object":"c","direction":[1,0,0]}));
    let c = curves(&s, "c");
    for i in 0..c.len() {
        assert!((c.strand_length(i) - before[i]).abs() < 1e-4);
    }
}

#[test]
fn comb_field_and_clump_onto_guides() {
    let mut s = furry();
    {
        let i = s.find("ball").unwrap();
        let o = s.obj_mut(i);
        let f: Vec<[f32; 3]> = o.mesh.positions().iter().map(|_| [0.0, -1.0, 0.0]).collect();
        o.mesh.set_attr(crate::AttrDomain::Vertex, "flow", crate::AttrData::Vec3(f)).unwrap();
    }
    ok(&mut s, json!({"op":"hair_comb","object":"c","field":"flow","lift":0.0}));
    let e = err(&mut s, json!({"op":"hair_comb","object":"c","field":"nope"}));
    assert_eq!(e["field"], "field");
    // Full clump with shape 0: every child's tip lands on its guide's tip
    // region (children shorter or equal: on the guide polyline).
    ok(&mut s, json!({"op":"hair_clump","object":"c","factor":1,"shape":0}));
    let c = curves(&s, "c");
    let g = curves(&s, "g");
    for i in (0..c.len()).step_by(97) {
        let gi = c.guide_index[i] as usize;
        let tip = c.strand(i)[7];
        let gs = g.strand(gi);
        let d = gs.iter().map(|p| crate::math::length(crate::math::sub(*p, tip))).fold(f32::MAX, f32::min);
        assert!(d < 0.02, "child {i} tip {d} from its guide");
    }
    // Guides without guides of their own need guides or guide_distance.
    let e = err(&mut s, json!({"op":"hair_clump","object":"g"}));
    assert_eq!(e["field"], "guides");
    let e = err(&mut s, json!({"op":"hair_frizz","object":"ball"}));
    assert_eq!(e["field"], "object");
}

#[test]
fn set_attributes_variation_and_export() {
    let mut s = furry();
    let r = ok(
        &mut s,
        json!({"op":"hair_set_attributes","object":"c","radius":0.001,"tip_radius":0.0002,"melanin":0.6,"melanin_variation":0.2,"melanin_redness":0.3,"seed":4}),
    );
    assert_eq!(r["hair"]["colored"], true);
    assert_eq!(r["hair"]["radius"], json!([0.001f32, 0.0002f32]));
    let c = curves(&s, "c");
    assert!(c.melanin.iter().all(|m| (0.4 - 1e-6..=0.8 + 1e-6).contains(m)));
    let spread = c.melanin.iter().cloned().fold(0.0f32, f32::max) - c.melanin.iter().cloned().fold(1.0f32, f32::min);
    assert!(spread > 0.3, "{spread}");
    assert!(c.melanin_redness.iter().all(|r| (*r - 0.3).abs() < 1e-6));
    ok(&mut s, json!({"op":"hair_set_attributes","object":"c","color":[0.2,0.1,0.05]}));
    assert_eq!(curves(&s, "c").color_of(5), [0.2, 0.1, 0.05]);
    ok(&mut s, json!({"op":"hair_set_attributes","object":"c","clear_color":true}));
    assert!(curves(&s, "c").color.is_empty());
    let e = err(&mut s, json!({"op":"hair_set_attributes","object":"c","melanin":2}));
    assert_eq!(e["field"], "melanin");
    let r = ok(&mut s, json!({"op":"export_glb","objects":["c"]}));
    assert!(r["stats"]["line_segments"].as_u64().unwrap() == 2000 * 7);
}

// ---- strokes and painted maps ----

#[test]
fn strokes_comb_add_delete_and_undo() {
    let mut s = furry();
    let before = curves(&s, "c");
    // A comb stroke across the front (+Z) of the ball.
    let r = ok(
        &mut s,
        json!({"op":"hair_stroke","object":"c","brush":"comb","points":[[-0.3,0.0,0.42],[0.3,0.0,0.42]],"radius":0.2}),
    );
    let touched = r["stroke"]["touched"].as_u64().unwrap();
    assert!(touched > 20 && touched < 2000, "{r}");
    let c = curves(&s, "c");
    for i in 0..c.len() {
        assert!((c.strand_length(i) - before.strand_length(i)).abs() < 1e-4);
        if c.strand(i)[0][2] < 0.0 {
            assert_eq!(c.strand(i), before.strand(i), "back strand {i} moved");
        }
    }
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(curves(&s, "c"), before);
    // Add by surface point (face 0's corners), then delete with a dab.
    let face_deg = {
        let m = &s.object("ball").unwrap().mesh;
        m.face_degree(crate::FaceId::new(200))
    };
    let w = vec![1.0 / face_deg as f32; face_deg];
    let r = ok(
        &mut s,
        json!({"op":"hair_stroke","object":"c","brush":"add","surface_points":[{"face":200,"weights":w}],"radius":0.1,"count":50,"seed":2}),
    );
    assert_eq!(r["stroke"]["added"], 50);
    assert_eq!(r["hair"]["strands"], 2050);
    let c = curves(&s, "c");
    c.validate().unwrap();
    assert_eq!(c.guide_index.len(), 2050);
    let r = ok(
        &mut s,
        json!({"op":"hair_stroke","object":"c","brush":"delete","points":[[0,0.5,0]],"radius":0.15}),
    );
    assert!(r["stroke"]["removed"].as_u64().unwrap() > 0);
    // Errors.
    for (cmd, field) in [
        (json!({"op":"hair_stroke","object":"c","brush":"comb","radius":0.1}), "points"),
        (json!({"op":"hair_stroke","object":"c","brush":"cut","points":[[0,0,0]],"radius":0.1}), "length"),
        (json!({"op":"hair_stroke","object":"c","brush":"density","points":[[0,0,0]],"radius":0.1}), "density"),
        (json!({"op":"hair_stroke","object":"c","brush":"comb","points":[[0,0,0]],"radius":0}), "radius"),
        (json!({"op":"hair_stroke","object":"c","brush":"add","surface_points":[{"face":200,"weights":[1.0]}],"radius":0.1}), "surface_points[0].weights"),
    ] {
        let e = err(&mut s, cmd.clone());
        assert_eq!(e["field"], field, "{cmd} -> {e}");
    }
    let e = err(
        &mut s,
        json!({"op":"hair_stroke","object":"c","brush":"add","points":[[0,0,0.5]],"radius":0.1,"count":40000000}),
    );
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    // A stroke far away warns.
    let r = ok(
        &mut s,
        json!({"op":"hair_stroke","object":"c","brush":"puff","points":[[9,9,9]],"radius":0.1}),
    );
    assert!(r["warnings"][0].as_str().unwrap().contains("touched no strands"));
}

#[test]
fn painted_length_map_and_blended_attributes() {
    let mut s = ball();
    {
        let i = s.find("ball").unwrap();
        let o = s.obj_mut(i);
        // Long on top, short below: weight = (y + 0.5).
        let w: Vec<f32> = o.mesh.positions().iter().map(|p| (p[1] + 0.5).clamp(0.0, 1.0)).collect();
        o.mesh.set_attr(crate::AttrDomain::Vertex, "back", crate::AttrData::F32(w)).unwrap();
    }
    ok(
        &mut s,
        json!({"op":"hair_generate","object":"ball","name":"fur","count":3000,"length":0.1,"length_group":"back"}),
    );
    let c = curves(&s, "fur");
    for i in 0..c.len() {
        let y = c.strand(i)[0][1];
        let want = 0.1 * (y + 0.5).clamp(1e-3, 1.0);
        assert!((c.strand_length(i) - want).abs() < 0.01, "y {y}: {} vs {want}", c.strand_length(i));
    }
    let e = err(&mut s, json!({"op":"hair_generate","object":"ball","length_group":"nope"}));
    assert_eq!(e["field"], "length_group");
    // Melanin painted with the same group: dark on top, the base below.
    ok(&mut s, json!({"op":"hair_set_attributes","object":"fur","melanin":1.0,"vertex_group":"back"}));
    let c = curves(&s, "fur");
    for i in 0..c.len() {
        let y = c.strand(i)[0][1];
        let w = (y + 0.5).clamp(0.0, 1.0);
        let want = crate::strands::DEFAULT_MELANIN + (1.0 - crate::strands::DEFAULT_MELANIN) * w;
        assert!((c.melanin[i] - want).abs() < 0.03, "y {y}: {} vs {want}", c.melanin[i]);
    }
}

// ---- review fixes: curl budgets, operand checks, thread counts ----

#[test]
fn curl_respects_points_per_strand() {
    let mut s = ball();
    ok(&mut s, json!({"op":"hair_generate","object":"ball","name":"long","count":20,"points":600,"length":0.2}));
    // 599 segments x 2 + 1 = 1199 points per strand: over 1024.
    let e = err(&mut s, json!({"op":"hair_curl","object":"long","subdivision":1}));
    assert_eq!(e["code"], "invalid_argument", "{e}");
    assert_eq!(e["field"], "subdivision", "{e}");
    assert!(e["message"].as_str().unwrap().contains("1024"), "{e}");
    ok(&mut s, json!({"op":"hair_curl","object":"long","subdivision":0}));
    ok(&mut s, json!({"op":"hair_generate","object":"ball","name":"edge","count":20,"points":512,"length":0.2}));
    // 511 x 2 + 1 = 1023: allowed, and the result says so.
    let r = ok(&mut s, json!({"op":"hair_curl","object":"edge","subdivision":1}));
    assert_eq!(r["hair"]["points"], 20 * 1023, "{r}");
    curves(&s, "edge").validate().unwrap();
    ok(&mut s, json!({"op":"hair_generate","object":"ball","name":"edge2","count":20,"points":513,"length":0.2}));
    let e = err(&mut s, json!({"op":"hair_curl","object":"edge2","subdivision":1}));
    assert_eq!(e["field"], "subdivision", "{e}");
}

#[test]
fn curl_is_checked_against_the_hair_budget() {
    let mut s = ball();
    ok(&mut s, json!({"op":"hair_generate","object":"ball","name":"fur","count":80000,"points":8}));
    // 7 x 65 + 1 = 456 points x 80,000 strands: over the 32 Mi per object,
    // refused by the budget before any work.
    let e = err(&mut s, json!({"op":"hair_curl","object":"fur","subdivision":64}));
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(e["limit_kind"], "hair_points", "{e}");
    assert_eq!(e["field"], "subdivision", "{e}");
    assert_eq!(e["estimated_faces"], 80000u64 * 456, "{e}");
    let msg = e["message"].as_str().unwrap();
    assert!(msg.starts_with("hair_curl would make about 36480000 strand points"), "{e}");
    assert_eq!(curves(&s, "fur").num_points(), 80000 * 8);
}

/// The reviewer's probe: four objects of 16 Mi points fill the 64 Mi
/// session total; curling one (subdivision 1, about doubling it) must be
/// refused. About 1 GB of memory: run with `--ignored` (the gate does).
#[test]
#[ignore]
fn curl_respects_the_session_hair_total() {
    let mut s = ball();
    for k in 0..4 {
        ok(&mut s, json!({"op":"hair_generate","object":"ball","name":format!("h{k}"),"count":2097152,"points":8}));
    }
    let e = err(&mut s, json!({"op":"hair_curl","object":"h0","subdivision":1}));
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(e["limit_kind"], "hair_points_total", "{e}");
    assert_eq!(e["field"], "subdivision", "{e}");
    // subdivision 0 keeps the count: allowed.
    ok(&mut s, json!({"op":"hair_curl","object":"h0","subdivision":0}));
}

#[test]
fn hair_operands_are_refused_at_any_depth() {
    let mut s = furry();
    ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"box"}));
    let e = err(&mut s, json!({"op":"check_poke_through","object":"box","against":"c"}));
    assert_eq!(e["field"], "against", "{e}");
    assert!(e["message"].as_str().unwrap().contains("hair object"), "{e}");
    let e = err(&mut s, json!({"op":"place","object":"box","on":["ball","c"]}));
    assert_eq!(e["field"], "on", "{e}");
}

#[test]
fn tiny_min_distance_is_fast() {
    let mut s = ball();
    let t = std::time::Instant::now();
    let r = ok(
        &mut s,
        json!({"op":"hair_generate","object":"ball","name":"fur","count":200000,"points":2,"min_distance":1e-30}),
    );
    assert_eq!(r["hair"]["strands"], 200000, "{r}");
    // Quadratic thinning took minutes here; linear is well under a second
    // in release (generous bound for debug builds).
    assert!(t.elapsed().as_secs() < 30, "{:?}", t.elapsed());
}

/// Every hair op gives the same bits on 1 thread and on several.
#[cfg(feature = "rayon")]
#[test]
fn hair_ops_are_thread_count_independent() {
    fn run_all() -> Vec<crate::strands::Curves> {
        let mut s = ball();
        ok(&mut s, json!({"op":"hair_generate","object":"ball","name":"g","count":400,"length":0.1,"points":8,"seed":4}));
        ok(&mut s, json!({"op":"hair_interpolate","object":"g","name":"c","count":20000,"seed":4}));
        let mut out = vec![curves(&s, "g"), curves(&s, "c")];
        for cmd in [
            json!({"op":"hair_trim","object":"c","length":0.07,"random":0.3,"seed":2}),
            json!({"op":"hair_frizz","object":"c","distance":0.004,"seed":3}),
            json!({"op":"hair_smooth","object":"c","iterations":4,"weight":0.5}),
            json!({"op":"hair_straighten","object":"c","amount":0.3}),
            json!({"op":"hair_clump","object":"c","guide_distance":0.05,"factor":0.8}),
            json!({"op":"hair_curl","object":"c","radius":0.004,"subdivision":1,"guide_distance":0.03,"seed":5}),
            json!({"op":"hair_comb","object":"c","direction":[0,-1,0],"amount":0.4}),
            json!({"op":"hair_set_attributes","object":"c","melanin":0.6,"melanin_variation":0.2,"seed":6}),
            json!({"op":"hair_stroke","object":"c","brush":"puff","points":[[0,0,0.5],[0.3,0.2,0.4]],"radius":0.2}),
            json!({"op":"hair_stroke","object":"c","brush":"density","points":[[0,0.5,0]],"radius":0.2,"density":3000,"seed":7}),
            json!({"op":"hair_stroke","object":"c","brush":"snake_hook","points":[[0,0.58,0],[0.2,0.58,0.1]],"radius":0.1}),
            json!({"op":"hair_stroke","object":"c","brush":"slide","points":[[0,0.5,0],[0.1,0.49,0]],"radius":0.2}),
        ] {
            ok(&mut s, cmd);
            out.push(curves(&s, "c"));
        }
        out
    }
    let pool = |n| rayon::ThreadPoolBuilder::new().num_threads(n).build().unwrap();
    let one = pool(1).install(run_all);
    for n in [2usize, 4, 8] {
        let many = pool(n).install(run_all);
        for (k, (a, b)) in one.iter().zip(&many).enumerate() {
            let bits = |c: &crate::strands::Curves| c.positions.iter().flatten().map(|x| x.to_bits()).collect::<Vec<_>>();
            assert_eq!(a.offsets, b.offsets, "step {k}: {n} threads changed the strands");
            assert_eq!(bits(a), bits(b), "step {k}: {n} threads changed positions");
            assert_eq!(a, b, "step {k}: {n} threads changed attributes");
        }
    }
}

// ---- snake hook, slide, selection paint ----

#[test]
fn select_paints_a_group_that_masks_other_brushes() {
    let mut s = furry();
    let before = curves(&s, "c");
    // Paint the top of the ball, then comb with it as the mask.
    let r = ok(
        &mut s,
        json!({"op":"hair_stroke","object":"c","brush":"select","paint_group":"top","points":[[0,0.5,0]],"radius":0.3,"falloff":"constant"}),
    );
    assert_eq!(r["changed_objects"], json!(["ball"]), "{r}");
    assert!(r["stroke"]["touched"].as_u64().unwrap() > 0, "{r}");
    assert_eq!(curves(&s, "c"), before);
    ok(
        &mut s,
        json!({"op":"hair_stroke","object":"c","brush":"comb","vertex_group":"top","points":[[-0.6,0,0],[0.6,0,0]],"radius":2.0,"falloff":"constant"}),
    );
    let c = curves(&s, "c");
    let (mut top, mut low) = (0, 0);
    for i in 0..c.len() {
        let y = c.strand(i)[0][1];
        if y < 0.3 {
            assert_eq!(c.strand(i), before.strand(i), "unselected strand {i} moved");
            low += 1;
        } else if y > 0.45 && c.strand(i) != before.strand(i) {
            top += 1;
        }
    }
    assert!(top > 5 && low > 100, "{top} {low}");
    // Undo restores the group too.
    ok(&mut s, json!({"op":"undo"}));
    ok(&mut s, json!({"op":"undo"}));
    assert!(s.object("ball").unwrap().mesh.attr(crate::AttrDomain::Vertex, "top").is_none());
    for (cmd, field) in [
        (json!({"op":"hair_stroke","object":"c","brush":"select","points":[[0,0.5,0]],"radius":0.1}), "paint_group"),
        (json!({"op":"hair_stroke","object":"c","brush":"select","paint_group":"g","value":2,"points":[[0,0.5,0]],"radius":0.1}), "value"),
        (json!({"op":"hair_stroke","object":"c","brush":"select","paint_group":"g","tag":"x","points":[[0,0.5,0]],"radius":0.1}), "tag"),
        (json!({"op":"hair_stroke","object":"c","brush":"comb","vertex_group":"nope","points":[[0,0.5,0],[0,0.4,0]],"radius":0.1}), "vertex_group"),
    ] {
        let e = err(&mut s, cmd.clone());
        assert_eq!(e["field"], field, "{cmd} -> {e}");
    }
}

#[test]
fn snake_hook_and_slide_through_the_api() {
    let mut s = furry();
    let before = curves(&s, "c");
    let r = ok(
        &mut s,
        json!({"op":"hair_stroke","object":"c","brush":"snake_hook","points":[[0,0.58,0],[0.2,0.58,0]],"radius":0.06}),
    );
    assert!(r["stroke"]["touched"].as_u64().unwrap() > 0, "{r}");
    let c = curves(&s, "c");
    for i in 0..c.len() {
        assert_eq!(c.strand(i)[0], before.strand(i)[0]);
        assert!((c.strand_length(i) - before.strand_length(i)).abs() < 1e-4);
    }
    let r = ok(
        &mut s,
        json!({"op":"hair_stroke","object":"c","brush":"slide","points":[[0,0.5,0],[0.1,0.49,0]],"radius":0.1}),
    );
    let moved = r["stroke"]["touched"].as_u64().unwrap();
    assert!(moved > 0, "{r}");
    let c = curves(&s, "c");
    c.validate().unwrap();
    // Roots stay on the ball (radius 0.5, faceted: within a few mm).
    for i in 0..c.len() {
        let p = c.strand(i)[0];
        let d = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
        assert!((d - 0.5).abs() < 0.01, "strand {i} root at {d}");
    }
    let e = err(&mut s, json!({"op":"hair_stroke","object":"c","brush":"slide","points":[[0,0.5,0]],"radius":0.1}));
    assert_eq!(e["code"], "invalid_argument", "{e}");
    assert_eq!(e["field"], "points", "{e}");
}

#[test]
fn add_and_density_respect_the_mask() {
    let mut s = furry();
    // "mane": the top cap of the ball only.
    {
        let i = s.find("ball").unwrap();
        let o = s.obj_mut(i);
        let w: Vec<f32> = o.mesh.positions().iter().map(|p| if p[1] > 0.3 { 1.0 } else { 0.0 }).collect();
        o.mesh.set_attr(crate::AttrDomain::Vertex, "mane", crate::AttrData::F32(w)).unwrap();
    }
    let n0 = curves(&s, "c").len();
    // A big dab over the whole ball: new strands only in the mane.
    let r = ok(
        &mut s,
        json!({"op":"hair_stroke","object":"c","brush":"add","vertex_group":"mane","points":[[0,0,0]],"radius":2.0,"count":400,"seed":3}),
    );
    assert!(r["stroke"]["added"].as_u64().unwrap() > 300, "{r}");
    let c = curves(&s, "c");
    for i in n0..c.len() {
        assert!(c.strand(i)[0][1] > 0.25, "new strand {i} outside the mane: {:?}", c.strand(i)[0]);
    }
    let below = |c: &crate::strands::Curves| (0..c.len()).filter(|&i| c.strand(i)[0][1] < 0.25).count();
    let below_before = below(&c);
    ok(
        &mut s,
        json!({"op":"hair_stroke","object":"c","brush":"density","vertex_group":"mane","points":[[0,0,0]],"radius":2.0,"density":40000,"seed":4}),
    );
    // Below the mane nothing was added or thinned.
    assert_eq!(below(&curves(&s, "c")), below_before);
    // select with tag names the tag field.
    let e = err(&mut s, json!({"op":"hair_stroke","object":"c","brush":"select","paint_group":"g","tag":"x","points":[[0,0.5,0]],"radius":0.1}));
    assert_eq!(e["field"], "tag", "{e}");
}
