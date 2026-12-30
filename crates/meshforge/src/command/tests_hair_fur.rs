//! `hair_fur` through the command API (fur on a ball and a box: no
//! characters).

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
        json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","radius":0.1,"segments":24,"rings":12}),
    );
    s
}

fn glb_json(glb: &[u8]) -> Value {
    let jlen = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    serde_json::from_slice(&glb[20..20 + jlen]).unwrap()
}

#[test]
fn shells_fins_materials_and_export() {
    let mut s = ball();
    let tris = s.object("ball").unwrap().mesh.triangulate().len();
    let r = ok(
        &mut s,
        json!({"op":"hair_fur","object":"ball","layers":8,"length":0.03,"gravity":0,"texture":{"size":64}}),
    );
    let f = &r["hair_fur"];
    assert_eq!(f["objects"], json!(["ball_fur", "ball_fur_fins"]), "{r}");
    assert_eq!(f["layers"], 8);
    assert_eq!(f["images"], json!(["ball_fur_shell", "ball_fur_fin"]));
    let cut: Vec<f64> = f["cutoffs"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    assert_eq!(cut.len(), 8);
    assert!(cut.windows(2).all(|w| w[0] < w[1]) && cut[0] > 0.0 && cut[7] < 1.0, "{cut:?}");
    assert_eq!(f["materials"].as_array().unwrap().len(), 9);
    assert_eq!(f["triangles"][0].as_u64().unwrap() as usize, 8 * tris);
    // Every shell face sits on its own layer's material: the outer layers
    // are farther out (gravity 0: radius 0.1 + length (k+1)/8).
    let shells = &s.object("ball_fur").unwrap().mesh;
    assert_eq!(shells.num_faces(), 8 * tris);
    let mats = shells.attr(crate::attr::AttrDomain::Face, crate::attr::MATERIAL).and_then(|a| a.as_i32()).unwrap();
    let mut per = vec![0usize; s.materials().len()];
    for f in shells.faces() {
        let m = mats[f.index()] as usize;
        per[m] += 1;
        let k = s.materials()[m].name.trim_start_matches("ball_fur_layer").parse::<usize>().unwrap();
        let v = shells.from_vertex(shells.face_halfedges(f).next().unwrap());
        let p = shells.position(v);
        let r = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
        let want = 0.1 + 0.03 * (k + 1) as f32 / 8.0;
        assert!((r - want).abs() < 2e-3, "layer {k}: r {r} want {want}");
        assert_eq!(s.materials()[m].alpha_cutoff, Some(cut[k] as f32));
    }
    assert_eq!(per.iter().filter(|&&n| n == tris).count(), 8, "{per:?}");
    // Fins: double sided, two triangles per fin.
    let fins = &s.object("ball_fur_fins").unwrap().mesh;
    assert!(fins.num_faces() > 0 && fins.num_faces() % 2 == 0);
    assert_eq!(f["triangles"][1].as_u64().unwrap() as usize, fins.num_faces());
    // Export: nine MASK materials with their cutoffs, both textures.
    let r = ok(&mut s, json!({"op":"export_glb","objects":["ball_fur","ball_fur_fins"]}));
    let glb = crate::io::base64::decode(r["glb_base64"].as_str().unwrap()).unwrap();
    let doc = glb_json(&glb);
    let ms = doc["materials"].as_array().unwrap();
    assert_eq!(ms.len(), 9, "{}", doc["materials"]);
    assert!(ms.iter().all(|m| m["alphaMode"] == "MASK"));
    assert_eq!(doc["images"].as_array().unwrap().len(), 2);
    // Repeat wrap (glTF's default: no sampler or REPEAT).
    for smp in doc["samplers"].as_array().into_iter().flatten() {
        for k in ["wrapS", "wrapT"] {
            assert!(smp.get(k).is_none() || smp[k] == 10497, "{smp}");
        }
    }
    // Undo removes both objects and the materials.
    ok(&mut s, json!({"op":"undo"}));
    assert!(s.object("ball_fur").is_none() && s.object("ball_fur_fins").is_none());
    assert!(s.materials().is_empty());
}

#[test]
fn deterministic_names_and_options() {
    let cmd = json!({"op":"hair_fur","object":"ball","layers":4,"fin_min_angle_deg":20,"texture":{"size":32,"seed":3}});
    let mut a = ball();
    let mut b = ball();
    let ra = ok(&mut a, cmd.clone());
    let rb = ok(&mut b, cmd.clone());
    assert_eq!(ra["hair_fur"], rb["hair_fur"]);
    for n in ["ball_fur", "ball_fur_fins"] {
        assert_eq!(a.object(n).unwrap().mesh.positions(), b.object(n).unwrap().mesh.positions());
    }
    // A second call gets unique names; fins false makes one object.
    let r = ok(&mut a, json!({"op":"hair_fur","object":"ball","layers":2,"fins":false,"texture":{"size":16}}));
    assert_eq!(r["hair_fur"]["objects"], json!(["ball_fur.1"]), "{r}");
    assert_eq!(r["hair_fur"]["triangles"][1], 0);
    assert_eq!(r["hair_fur"]["images"].as_array().unwrap().len(), 1);
    // A flat grid with a fin angle has no sharp edge but its border.
    let mut g = Session::new();
    ok(&mut g, json!({"op":"create_primitive","kind":"grid","name":"rug","nx":4,"ny":4}));
    let r = ok(&mut g, json!({"op":"hair_fur","object":"rug","layers":2,"fin_min_angle_deg":10,"texture":{"size":16}}));
    // Border edges (one face) always count as sharp: 16 border edges.
    assert_eq!(r["hair_fur"]["triangles"][1], 32, "{r}");
}

#[test]
fn errors_and_budget() {
    let mut s = ball();
    for (cmd, field) in [
        (json!({"op":"hair_fur","object":"ball","layers":0}), "layers"),
        (json!({"op":"hair_fur","object":"ball","layers":65}), "layers"),
        (json!({"op":"hair_fur","object":"ball","length":0}), "length"),
        (json!({"op":"hair_fur","object":"ball","length":1e12}), "length"),
        (json!({"op":"hair_fur","object":"ball","gravity":2}), "gravity"),
        (json!({"op":"hair_fur","object":"ball","uv_scale":-1}), "uv_scale"),
        (json!({"op":"hair_fur","object":"ball","fin_min_angle_deg":181}), "fin_min_angle_deg"),
        (json!({"op":"hair_fur","object":"ball","texture":{"size":8}}), "texture.size"),
        (json!({"op":"hair_fur","object":"ball","texture":{"density":1.5}}), "texture.density"),
        (json!({"op":"hair_fur","object":"ball","texture":{"length_random":-0.1}}), "texture.length_random"),
        (json!({"op":"hair_fur","object":"ball","texture":{"color":[2,0,0]}}), "texture.color"),
        (json!({"op":"hair_fur","object":"ball","name":" "}), "name"),
    ] {
        let e = err(&mut s, cmd.clone());
        assert_eq!(e["code"], "invalid_argument", "{cmd}: {e}");
        assert_eq!(e["field"], field, "{cmd}: {e}");
    }
    let e = err(&mut s, json!({"op":"hair_fur","object":"nope"}));
    assert_eq!(e["code"], "unknown_object", "{e}");
    // A hair object is not a mesh.
    ok(&mut s, json!({"op":"hair_generate","object":"ball","name":"hair","count":50,"length":0.05}));
    let e = err(&mut s, json!({"op":"hair_fur","object":"hair"}));
    assert_eq!(e["code"], "invalid_argument", "{e}");
    // Budget: the prediction bounds the real count and refuses up front.
    let m = &s.object("ball").unwrap().mesh;
    let pred = hair_fur_cmd::predict_faces(m, Some(16), Some(true));
    let r = ok(&mut s, json!({"op":"hair_fur","object":"ball","texture":{"size":16}}));
    let made = r["hair_fur"]["triangles"][0].as_u64().unwrap() + r["hair_fur"]["triangles"][1].as_u64().unwrap();
    assert!(made <= pred && pred <= made * 2, "made {made} predicted {pred}");
    ok(&mut s, json!({"op":"set_limits","max_faces":500}));
    let n = s.materials().len();
    let e = err(&mut s, json!({"op":"hair_fur","object":"ball","name":"big"}));
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert!(s.object("big").is_none() && s.materials().len() == n);
}

/// A plain cube, whose faces have UVs of their own: neighbours agree at
/// some corners and not at others. Also two at one place, and a needle.
#[test]
fn fur_on_boxes() {
    for (what, extra, boxes) in [
        ("cube", vec![], 1),
        (
            "two at one place",
            vec![
                json!({"op":"array","object":"a","count":2,"offset":[0,0,0]}),
            ],
            2,
        ),
        (
            "needle",
            vec![json!({"op":"transform","object":"a","target":"object","scale":[1,0.0001,0.0001]})],
            1,
        ),
    ] {
        let mut s = Session::new();
        ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":"a"}));
        for c in extra {
            ok(&mut s, c);
        }
        let r = ok(
            &mut s,
            json!({"op":"hair_fur","object":"a","layers":3,"length":0.03,"texture":{"size":16}}),
        );
        assert_eq!(r["hair_fur"]["triangles"][0], 36 * boxes, "{what}: {r}");
        let m = &s.object("a_fur").unwrap().mesh;
        m.validate().unwrap();
        let mats = m.attr(crate::attr::AttrDomain::Face, crate::attr::MATERIAL).and_then(|a| a.as_i32()).unwrap();
        for (i, f) in m.faces().enumerate() {
            let name = &s.materials()[mats[f.index()] as usize].name;
            assert_eq!(*name, format!("a_fur_layer{}", i / (12 * boxes)), "{what}");
        }
        ok(&mut s, json!({"op":"export_glb","objects":["a_fur","a_fur_fins"]}));
    }
}
