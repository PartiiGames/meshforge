//! `cloth_simulate` with moving colliders (`collider_motion`) and pins bound
//! to a collider (`pin_to`).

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

fn positions(s: &Session, name: &str) -> Vec<[f32; 3]> {
    let o = s.objects.iter().find(|o| o.name == name).unwrap();
    o.mesh.positions().to_vec()
}

/// The doc's skirt: a ringed open tube around a cylinder body.
fn skirt_scene(s: &mut Session) {
    ok(s, json!({"op":"create_primitive","kind":"cylinder","name":"body","radius":0.15,"height":0.8,"segments":32}));
    ok(s, json!({"op":"create_primitive","kind":"cylinder","name":"skirt","radius":0.16,"height":0.4,"segments":32,"capped":false,"center":[0,0.1,0]}));
    ok(s, json!({"op":"loop_cut","object":"skirt","select":{"edges":"vertical"},"cuts":15}));
}

fn skirt_cmd() -> Value {
    json!({"op":"cloth_simulate","object":"skirt","colliders":["body"],
        "pin":{"in_box":{"min":[-1,0.29,-1],"max":[1,1,1]},"domain":"vertices"},"pin_to":"body",
        "collider_motion":[{"object":"body","keys":[{"frame":0},{"frame":24,"rotate":[0,180,0],"translate":[0.6,0,0]}]}],
        "frames":36,"until_rest":false})
}

#[test]
fn skirt_follows_a_turning_moving_body() {
    let mut s = Session::new();
    skirt_scene(&mut s);
    let body_before = positions(&s, "body");
    let r = ok(&mut s, skirt_cmd());
    let c = &r["cloth"];
    assert_eq!(c["pins_bound"], 32, "{r}");
    assert_eq!(c["pinned"], 32, "{r}");
    assert_eq!(c["moving"], json!(["body"]), "{r}");
    assert_eq!(c["penetrations"], 0, "{r}");
    assert_eq!(c["frames"], 36, "{r}");
    assert!(c.get("pin_drift").is_none(), "pins are exact: {r}");
    // The body ended at x = 0.6 (turned half a turn); the skirt came along
    // and its waistband is still 0.16 from the body's axis.
    let p = positions(&s, "skirt");
    let top: Vec<_> = p.iter().filter(|q| q[1] > 0.29).collect();
    assert_eq!(top.len(), 32);
    for q in &top {
        let r = ((q[0] - 0.6).powi(2) + q[2].powi(2)).sqrt();
        assert!((r - 0.16).abs() < 1e-3, "waistband vertex {q:?}");
    }
    let mean_x = p.iter().map(|q| q[0]).sum::<f32>() / p.len() as f32;
    assert!((mean_x - 0.6).abs() < 0.05, "skirt centre x {mean_x}");
    // The collider object is not changed.
    assert_eq!(positions(&s, "body"), body_before);
    // Undo restores the skirt.
    ok(&mut s, json!({"op":"undo"}));
    assert!(positions(&s, "skirt").iter().all(|q| q[0].abs() < 0.2));
}

#[test]
fn same_bits_every_run() {
    let go = || {
        let mut s = Session::new();
        skirt_scene(&mut s);
        ok(&mut s, skirt_cmd());
        positions(&s, "skirt")
    };
    assert_eq!(go(), go());
}

#[cfg(feature = "weights")]
#[test]
fn skinned_body_keys_a_pose() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"cylinder","name":"arm","radius":0.2,"height":2,"segments":16,"center":[0,1,0]}));
    ok(&mut s, json!({"op":"loop_cut","object":"arm","select":{"edges":"vertical"},"cuts":7}));
    ok(&mut s, json!({"op":"create_skeleton","name":"arm_rig","joints":[{"name":"upper","head":[0,0,0]},{"name":"lower","parent":"upper","head":[0,1,0],"tail":[0,2,0]}]}));
    ok(&mut s, json!({"op":"auto_weights","objects":["arm"],"skeleton":"arm_rig"}));
    // A sleeve around the lower arm, its cuff bound to the arm.
    ok(&mut s, json!({"op":"create_primitive","kind":"cylinder","name":"sleeve","radius":0.22,"height":0.6,"segments":16,"capped":false,"center":[0,1.5,0]}));
    ok(&mut s, json!({"op":"loop_cut","object":"sleeve","select":{"edges":"vertical"},"cuts":9}));
    let r = ok(&mut s, json!({"op":"cloth_simulate","object":"sleeve","colliders":["arm"],
        "pin":{"in_box":{"min":[-1,1.79,-1],"max":[1,3,1]},"domain":"vertices"},"pin_to":"arm",
        "collider_motion":[{"object":"arm","keys":[{"frame":0},{"frame":24,"rotations":{"lower":[60,0,0]}}]}],
        "frames":30,"until_rest":false,"gravity":[0,0,0]}));
    let c = &r["cloth"];
    assert_eq!(c["pins_bound"], 16, "{r}");
    assert_eq!(c["penetrations"], 0, "{r}");
    // The cuff (the cylinder's top ring, vertices 16..32) went round with
    // the forearm bent 60° about X at the elbow (y 1): from y 1.8 to about
    // 1 + 0.8·cos 60° = 1.4, z 0.8·sin 60° = 0.69.
    let p = positions(&s, "sleeve");
    let cuff: Vec<_> = (16..32).map(|i| p[i]).collect();
    let cz = cuff.iter().map(|q| q[2]).sum::<f32>() / 16.0;
    let cy = cuff.iter().map(|q| q[1]).sum::<f32>() / 16.0;
    assert!((cy - 1.4).abs() < 0.05 && (cz.abs() - 0.69).abs() < 0.05, "cuff centre y {cy} z {cz}: {r}");
}

#[test]
fn bad_motion_is_refused_with_a_field() {
    let mut s = Session::new();
    skirt_scene(&mut s);
    ok(&mut s, json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","radius":0.1}));
    let field = |s: &mut Session, extra: Value| {
        let mut c = json!({"op":"cloth_simulate","object":"skirt","colliders":["body"],"frames":2});
        for (k, v) in extra.as_object().unwrap() {
            c[k] = v.clone();
        }
        let e = err(s, c);
        assert_eq!(e["code"], "invalid_argument", "{e}");
        e["field"].as_str().unwrap().to_string()
    };
    // Not a listed collider.
    assert_eq!(field(&mut s, json!({"collider_motion":[{"object":"ball","keys":[{"frame":0}]}]})), "collider_motion");
    // Frames not increasing; no keys; twice.
    assert_eq!(field(&mut s, json!({"collider_motion":[{"object":"body","keys":[{"frame":3},{"frame":3}]}]})), "collider_motion");
    assert_eq!(field(&mut s, json!({"collider_motion":[{"object":"body","keys":[]}]})), "collider_motion");
    assert_eq!(
        field(&mut s, json!({"collider_motion":[{"object":"body","keys":[{"frame":0}]},{"object":"body","keys":[{"frame":0}]}]})),
        "collider_motion"
    );
    // Rotations on a collider with no skin.
    assert_eq!(
        field(&mut s, json!({"collider_motion":[{"object":"body","keys":[{"frame":0,"rotations":{"hip":[0,10,0]}}]}]})),
        "collider_motion"
    );
    // Each number in range, but pivot, size and translate together reach
    // past MAX_COORDINATE.
    let half = crate::MAX_COORDINATE * 0.6;
    assert_eq!(
        field(
            &mut s,
            json!({"collider_motion":[{"object":"body","pivot":[half,0,0],"keys":[{"frame":0,"translate":[half,0,0]}]}]})
        ),
        "collider_motion"
    );
    // Huge numbers.
    assert_eq!(
        field(&mut s, json!({"collider_motion":[{"object":"body","keys":[{"frame":0,"translate":[1e30,0,0]}]}]})),
        "collider_motion"
    );
    // pin_to: not a collider, and without pin.
    assert_eq!(field(&mut s, json!({"pin":{"vertices":[0]},"pin_to":"ball"})), "pin_to");
    assert_eq!(field(&mut s, json!({"pin_to":"body"})), "pin_to");
    // Nothing changed.
    assert!(positions(&s, "skirt").iter().all(|q| q[0].abs() < 0.2));
}

#[test]
fn moving_colliders_count_in_the_budget() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"grid","name":"cloth","nx":1,"ny":1,"size_x":1.0,"size_y":1.0}));
    ok(&mut s, json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","radius":0.3,"segments":256,"rings":128}));
    let base = json!({"op":"cloth_simulate","object":"cloth","colliders":["ball"],"frames":100000,"substeps":1,"until_rest":false});
    // Static: 4 vertices x 2 x 100000 frames is within the budget
    // (checked before it runs; not run here).
    let st: Command = serde_json::from_value(base.clone()).unwrap();
    assert!(s.check_cloth_work(&st).is_ok());
    let mut moving = base.clone();
    moving["collider_motion"] = json!([{"object":"ball","keys":[{"frame":0},{"frame":10,"translate":[0,1,0]}]}]);
    let e = err(&mut s, moving);
    assert_eq!(e["code"], "budget_exceeded", "{e}");
    assert_eq!(e["limit_kind"], "cloth", "{e}");
}

/// Warnings: keys at frame 0 that move the collider off its shown pose,
/// and a collider too fast for its size at these substeps.
#[test]
fn motion_warnings() {
    let mut s = Session::new();
    skirt_scene(&mut s);
    let mut c = skirt_cmd();
    c["collider_motion"][0]["keys"][0] = json!({"frame":0,"translate":[0.05,0,0]});
    c["frames"] = json!(2);
    let out = run(&mut s, c);
    let w = out.to_string();
    assert!(w.contains("differ from its pose now"), "{out}");
    assert!(!w.contains("passed through"), "{out}");
    // A 2 cm sphere crossing 1 m in a frame at 4 substeps.
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","radius":0.02}));
    ok(&mut s, json!({"op":"create_primitive","kind":"grid","name":"sheet","nx":8,"ny":8,"size_x":0.4,"size_y":0.4,"center":[0,0,0.5]}));
    let out = run(&mut s, json!({"op":"cloth_simulate","object":"sheet","colliders":["ball"],"substeps":4,
        "collider_motion":[{"object":"ball","keys":[{"frame":0},{"frame":1,"translate":[0,0,1]}]}],"frames":2,"until_rest":false}));
    assert_eq!(out["ok"], true, "{out}");
    assert!(out.to_string().contains("passed through"), "{out}");
}

/// Warnings on bound pins: far off the surface (more than 4x thickness)
/// and on sliver triangles.
#[test]
fn pin_binding_warnings() {
    // The skirt's waistband is 1 cm off the body: far for a 1 mm cloth.
    let mut s = Session::new();
    skirt_scene(&mut s);
    let mut c = skirt_cmd();
    c["thickness"] = json!(0.001);
    c["frames"] = json!(1);
    let out = run(&mut s, c);
    assert_eq!(out["ok"], true, "{out}");
    assert!(out.to_string().contains("from the surface of 'body' (more than 4x thickness)"), "{out}");
    assert!(!out.to_string().contains("sliver"), "{out}");
    // A pin over a sliver triangle (its third corner 1 mm off its 1 m edge).
    let mut s = Session::new();
    ok(&mut s, json!({"op":"import_obj","name":"col","data":"diAwIDAgMAp2IDEgMCAwCnYgMCAwIDEKdiAyIDAgMAp2IDMgMCAwCnYgMi41IDAgMC4wMDEKZiAxIDIgMwpmIDQgNSA2Cg=="}));
    ok(&mut s, json!({"op":"import_obj","name":"cloth","data":"diAwLjIgMC4wMDIgMC4yCnYgMi41IDAuMDAyIDAuMDAwNQp2IDAuNCAwLjAwMiAwLjIKZiAxIDIgMwo="}));
    let out = run(&mut s, json!({"op":"cloth_simulate","object":"cloth","colliders":["col"],
        "pin":{"in_box":{"min":[-10,-10,-10],"max":[10,10,10]},"domain":"vertices"},"pin_to":"col","frames":1,"until_rest":false}));
    assert_eq!(out["ok"], true, "{out}");
    assert!(out.to_string().contains("1 pins are bound to sliver triangles of 'col'"), "{out}");
}
