//! Brief replies: shape, per-request and session modes, errors stay full,
//! and full vs brief sizes on a 10-op prop batch (a chair).

use super::*;
use serde_json::Value;

fn run(s: &mut Session, cmd: &Value) -> (Value, usize) {
    let out = s.apply_json(&cmd.to_string());
    let n = out.len();
    (serde_json::from_str(&out).unwrap(), n)
}

fn ok(s: &mut Session, cmd: Value) -> Value {
    let (out, _) = run(s, &cmd);
    assert_eq!(out["ok"], true, "command {cmd} failed: {out}");
    out
}

fn brief(cmd: &Value) -> Value {
    let mut c = cmd.clone();
    match &mut c {
        Value::Array(a) => a.iter_mut().for_each(|x| x["reply"] = json!("brief")),
        x => x["reply"] = json!("brief"),
    }
    c
}

/// A 10-op prop batch: a chair.
fn chair() -> Value {
    json!([
        {"op":"create_primitive","kind":"cube","name":"seat"},
        {"op":"transform","object":"seat","target":"object","scale":[1,0.1,1],"translate":[0,0.5,0]},
        {"op":"bevel","object":"seat","width":0.02,"select":{"all":true}},
        {"op":"create_primitive","kind":"cylinder","name":"leg","radius":0.05,"height":0.5,"center":[0.4,0.25,0.4]},
        {"op":"duplicate","object":"leg","name":"leg2","translate":[-0.8,0,0]},
        {"op":"duplicate","object":"leg","name":"leg3","translate":[0,0,-0.8]},
        {"op":"duplicate","object":"leg","name":"leg4","translate":[-0.8,0,-0.8]},
        {"op":"create_primitive","kind":"cube","name":"back"},
        {"op":"transform","object":"back","target":"object","scale":[1,0.8,0.1],"translate":[0,0.95,-0.45]},
        {"op":"join","objects":["seat","leg","leg2","leg3","leg4","back"],"name":"chair"}
    ])
}

#[test]
fn brief_single_command_shape() {
    let mut s = Session::new();
    let r = ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"box","reply":"brief"}),
    );
    assert_eq!(
        r,
        json!({"ok":true,"result":{"op":"create_primitive","object":"box","ok":true,"new":["box"]},
            "objects":[{"name":"box","tris":12,"shells":1,"boundary_loops":0,
                "bbox":[[-0.5,-0.5,-0.5],[0.5,0.5,0.5]]}]})
    );
    // Deleted objects, undo labels and the redo depth.
    ok(&mut s, json!({"op":"duplicate","object":"box","name":"b2"}));
    let r = ok(
        &mut s,
        json!({"op":"delete_object","object":"b2","reply":"brief"}),
    );
    assert_eq!(r["result"]["deleted"], json!(["b2"]));
    assert_eq!(r["objects"], json!([{"name":"b2","deleted":true}]));
    let r = ok(&mut s, json!({"op":"undo","reply":"brief"}));
    assert_eq!(r["result"]["reverted"], json!(["delete_object b2"]));
    assert_eq!(r["redo"], 1);
    assert_eq!(r["objects"][0]["name"], "b2");
    // The payload of read commands is kept.
    let r = ok(
        &mut s,
        json!({"op":"query","object":"box","include":["counts"],"reply":"brief"}),
    );
    assert_eq!(r["result"]["query"]["counts"]["faces"], 6);
    let r = ok(&mut s, json!({"op":"export_glb","reply":"brief"}));
    assert_eq!(r["result"]["glb_base64"], GLB_ELIDED);
    let r = ok(&mut s, json!({"op":"export_glb","reply":"full"}));
    assert!(r["result"]["glb_base64"].as_str().unwrap().len() > 100);
    assert!(r["result"]["stats"]["tris"].as_u64().unwrap() > 0);
    // An open object reports its boundary loops.
    let r = ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"sheet","reply":"brief"}),
    );
    assert_eq!(r["objects"][0]["boundary_loops"], 1);
}

#[test]
fn brief_errors_stay_full() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"box"}),
    );
    let (e, _) = run(
        &mut s,
        &json!({"op":"query","object":"box","reply":"short"}),
    );
    assert_eq!(e["error"]["code"], "invalid_argument");
    assert_eq!(e["error"]["field"], "reply");
    let (e, _) = run(
        &mut s,
        &json!({"op":"extrude","object":"nope","distance":1,"reply":"brief"}),
    );
    assert_eq!(e["error"]["code"], "unknown_object");
    assert_eq!(e["error"]["available"], json!(["box"]));
    assert!(e["error"]["message"]
        .as_str()
        .unwrap()
        .contains("does not exist"));
    // A failed brief batch: what ran before it stays applied (a Session
    // does not roll back; `undo` does), and the reply says so.
    let (e, _) = run(
        &mut s,
        &brief(&json!([
            {"op":"create_primitive","kind":"cube","name":"a"},
            {"op":"transform","object":"zz","translate":[1,0,0]}
        ])),
    );
    assert_eq!(e["ok"], false);
    assert_eq!(e["failed_index"], 1);
    assert_eq!(e["error"]["code"], "unknown_object");
    assert_eq!(e["rolled_back"], false, "{e}");
    assert_eq!(e["applied"], 1, "{e}");
    assert_eq!(e["results"], json!([]), "the create line only echoed: {e}");
    assert_eq!(e["objects"][0]["name"], "a", "{e}");
    assert!(s.object("a").is_some(), "still applied");
}

#[test]
fn session_default_reply() {
    let mut s = Session::new();
    let r = ok(&mut s, json!({"op":"set_limits","default_reply":"brief"}));
    assert!(r["result"].get("limits").is_some());
    assert_eq!(s.reply_mode(), ReplyMode::Brief);
    let (out, _) = run(
        &mut s,
        &json!([
            {"op":"create_primitive","kind":"cube","name":"a"},
            {"op":"create_primitive","kind":"cube","name":"b","reply":"full"}
        ]),
    );
    // The brief create_primitive only echoed the request; the full result
    // is never dropped.
    let lines = out["results"].as_array().unwrap();
    assert_eq!(lines.len(), 1, "{out}");
    assert_eq!(out["applied"], 2);
    assert!(lines[0].get("counts").is_some(), "per-request full");
    assert_eq!(lines[0]["index"], 1);
    assert_eq!(out["objects"].as_array().unwrap().len(), 2);
    s.set_reply_mode(ReplyMode::Full);
    let r = ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c"}),
    );
    assert!(r["result"].get("counts").is_some());
    assert!(r.get("objects").is_none());
}

/// Full vs brief bytes on the chair batch and per command. Tokens are an
/// estimate (bytes / 4). Run with `--nocapture` to print the table.
#[test]
fn brief_reply_sizes() {
    let batch = chair();
    let mut full = Session::new();
    let mut short = Session::new();
    let (a, nf) = run(&mut full, &batch);
    let (b, nb) = run(&mut short, &brief(&batch));
    assert_eq!(a["ok"], true, "{a}");
    assert_eq!(b["ok"], true, "{b}");
    println!("chair batch (10 ops): full {nf} bytes (~{} tokens est.), brief {nb} bytes (~{} tokens est.)", nf / 4, nb / 4);
    println!("brief reply: {b}");
    // The summary: the joined chair (6 closed parts) and the named sources
    // joined away in the same batch.
    let objs = b["objects"].as_array().unwrap();
    let chair = objs.iter().find(|o| o["name"] == "chair").unwrap();
    assert_eq!(chair["shells"], 6);
    assert_eq!(chair["boundary_loops"], 0);
    assert_eq!(objs.len(), 7, "{b}");
    assert!(objs
        .iter()
        .any(|o| o["name"] == "leg2" && o["deleted"] == true));
    assert!(
        nb * 4 < nf,
        "brief {nb} should be under a quarter of full {nf}"
    );
    assert!(nb <= 1100, "brief chair reply is {nb} bytes, over 1,100");
    // Both sessions hold the same scene: brief changes only the reply.
    assert_eq!(full.objects, short.objects);
    // Per command.
    println!("| command | full bytes | brief bytes |");
    let mut f2 = Session::new();
    let mut b2 = Session::new();
    for c in batch.as_array().unwrap() {
        let (_, x) = run(&mut f2, c);
        let (_, y) = run(&mut b2, &brief(c));
        println!("| {} | {x} | {y} |", c["op"].as_str().unwrap());
    }
}

#[test]
fn brief_reports_selection_counts() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"box"}),
    );
    let r = ok(
        &mut s,
        json!({"op":"select","object":"box","select":{"faces_facing":[0,1,0]},"reply":"brief"}),
    );
    assert_eq!(r["result"]["selected"], json!({"faces": 1}));
    assert!(r["result"].get("selection").is_none());
}

#[test]
fn brief_batch_is_bounded() {
    let mut s = Session::new();
    let mut cmds = vec![json!({"op":"create_primitive","kind":"cube","name":"box"})];
    for _ in 0..499 {
        // A select line carries its count, so it is never dropped as an echo.
        cmds.push(json!({"op":"select","object":"box","select":{"all":true}}));
    }
    // A line with warnings early on is never cut.
    cmds[3] = json!({"op":"set_limits","max_total_faces":1});
    let (out, n) = run(&mut s, &brief(&Value::Array(cmds)));
    assert_eq!(out["ok"], true, "{out}");
    let lines = out["results"].as_array().unwrap();
    // The create_primitive line is counted in `applied`, not cut.
    assert_eq!(out["applied"], 500);
    assert_eq!(
        lines[0],
        json!({"truncated": 448, "hint": TRUNCATED_HINT}),
        "marker first"
    );
    assert_eq!(lines.len(), 1 + BRIEF_MAX_LINES + 1);
    assert_eq!(lines[1]["index"], 3);
    assert!(lines[1]["warnings"].is_array());
    assert_eq!(lines.last().unwrap()["index"], 499);
    assert!(n < 8_000, "500-step brief batch is {n} bytes");

    // Many objects: the summary keeps the last BRIEF_MAX_OBJECTS.
    let mut s = Session::new();
    let cmds: Vec<Value> = (0..40)
        .map(|i| json!({"op":"create_primitive","kind":"cube","name":format!("c{i}")}))
        .collect();
    let (out, _) = run(&mut s, &brief(&Value::Array(cmds)));
    let objs = out["objects"].as_array().unwrap();
    assert_eq!(objs.len(), BRIEF_MAX_OBJECTS + 1);
    assert_eq!(objs[0], json!({"truncated": 8, "hint": TRUNCATED_HINT}));
    assert_eq!(objs.last().unwrap()["name"], "c39");
    // The 8 objects the summary cut keep their create lines; the rest are
    // counted in `applied`.
    let lines = out["results"].as_array().unwrap();
    let names: Vec<&str> = lines
        .iter()
        .map(|l| l["new"][0].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["c0", "c1", "c2", "c3", "c4", "c5", "c6", "c7"],
        "{out}"
    );
    assert_eq!(out["applied"], 40);
}

#[test]
fn brief_query_lists_are_capped() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":10,"ny":10}),
    );
    ok(
        &mut s,
        json!({"op":"select","object":"g","select":{"all":true}}),
    );
    let q = json!({"op":"query","object":"g","include":["selection","faces"]});
    let full = ok(&mut s, q.clone());
    let nfaces = full["result"]["query"]["faces"].as_array().unwrap().len();
    assert!(nfaces > BRIEF_MAX_ITEMS);
    let r = ok(&mut s, brief(&q));
    let qb = &r["result"]["query"];
    assert_eq!(qb["faces"].as_array().unwrap().len(), BRIEF_MAX_ITEMS);
    assert!(qb["selection"]["ids"].as_array().unwrap().len() <= BRIEF_MAX_ITEMS);
    assert_eq!(qb["brief_truncated"]["hint"], TRUNCATED_HINT);
    assert!(
        qb["brief_truncated"]["truncated"].as_u64().unwrap() >= (nfaces - BRIEF_MAX_ITEMS) as u64
    );
}

#[test]
fn set_limits_rejects_before_changing_reply() {
    let mut s = Session::new();
    let (out, _) = run(
        &mut s,
        &json!({"op":"set_limits","default_reply":"brief","max_faces":0}),
    );
    assert_eq!(out["ok"], false);
    assert_eq!(s.reply_mode(), ReplyMode::Full);
}

#[test]
fn brief_elides_long_point_paths() {
    let mut s = Session::new();
    let short = ok(
        &mut s,
        json!({"op":"helix","turns":1,"segments_per_turn":8,"output":"path","reply":"brief"}),
    );
    assert_eq!(short["result"]["points"].as_array().unwrap().len(), 9);
    let long = ok(
        &mut s,
        json!({"op":"helix","turns":4,"segments_per_turn":32,"output":"path","reply":"brief"}),
    );
    assert_eq!(long["result"]["points"], "elided (129): reply full");
    assert!(long["result"]["path_length"].as_f64().unwrap() > 0.0);
    let full = ok(
        &mut s,
        json!({"op":"helix","turns":4,"segments_per_turn":32,"output":"path"}),
    );
    assert_eq!(full["result"]["points"].as_array().unwrap().len(), 129);
}

#[test]
fn brief_batch_drops_echo_lines() {
    let mut s = Session::new();
    let (out, n) = run(
        &mut s,
        &brief(&json!([
            {"op":"create_primitive","kind":"cube","name":"a"},
            {"op":"transform","object":"a","target":"object","translate":[0,0.5,0]},
            {"op":"set_material","object":"a","name":"wood","color":[0.5,0.3,0.1]},
            {"op":"duplicate","object":"a","name":"b","translate":[2,0,0]},
            {"op":"select","object":"a","select":{"faces_facing":[0,1,0]}},
            {"op":"extrude","object":"a","distance":0.2},
            {"op":"query","object":"b","include":["counts"]},
            {"op":"delete_object","object":"b"},
        ])),
    );
    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(out["applied"], 8);
    let lines = out["results"].as_array().unwrap();
    let kept: Vec<(&str, u64)> = lines
        .iter()
        .map(|l| (l["op"].as_str().unwrap(), l["index"].as_u64().unwrap()))
        .collect();
    assert_eq!(kept, [("select", 4), ("query", 6)], "{out}");
    assert_eq!(lines[0]["selected"], json!({"faces": 1}));
    assert_eq!(lines[1]["query"]["counts"]["faces"], 6);
    // The summary names what changed: `a`, and `b` (made and deleted in
    // the batch, listed because the batch named it).
    let objs = out["objects"].as_array().unwrap();
    assert_eq!(objs.len(), 2, "{out}");
    assert!(objs[0]["name"] == "a" && objs[0]["shells"] == 1);
    assert_eq!(objs[1], json!({"name":"b","deleted":true}));
    assert!(out.get("undo").is_none(), "no undo depth in brief replies");
    assert!(n < 900, "{n} bytes: {out}");

    // Warnings keep a line; a batch where nothing was dropped has no
    // `applied` and no indices.
    let mut s = Session::new();
    let (out, _) = run(
        &mut s,
        &brief(&json!([
            {"op":"create_primitive","kind":"cube","name":"a"},
            {"op":"select","object":"a","select":{"none":true}},
            {"op":"bevel","object":"a","width":0.1},
        ])),
    );
    let lines = out["results"].as_array().unwrap();
    assert!(lines.iter().all(|l| l["op"] != "create_primitive"), "{out}");
    let bevel = lines.iter().find(|l| l["op"] == "bevel").unwrap();
    assert!(bevel["warnings"].is_array(), "{out}");
    assert_eq!(bevel["index"], 2);
    let (out, _) = run(
        &mut s,
        &brief(&json!([
            {"op":"select","object":"a","select":{"all":true}},
            {"op":"query","object":"a","include":["counts"]},
        ])),
    );
    assert!(out.get("applied").is_none(), "{out}");
    assert!(out["results"][0].get("index").is_none(), "{out}");

    // Full results (a per-command "reply":"full") are never dropped.
    let (out, _) = run(
        &mut s,
        &json!([
            {"op":"transform","object":"a","target":"object","translate":[1,0,0],"reply":"brief"},
            {"op":"transform","object":"a","target":"object","translate":[1,0,0],"reply":"full"},
        ]),
    );
    assert_eq!(out["applied"], 2);
    assert_eq!(out["results"].as_array().unwrap().len(), 1);
    assert!(out["results"][0]["history"].is_object(), "{out}");
}

#[test]
fn echo_lines() {
    for l in [
        json!({"op":"create_primitive","object":"a","ok":true,"new":["a"]}),
        json!({"op":"transform","object":"a","ok":true}),
        json!({"op":"boolean","object":"a","ok":true,"new_tags":["cut_wall"]}),
        json!({"op":"revolve","object":"v","ok":true,"new":["v"],"closed":true}),
        json!({"op":"array","object":"a","ok":true,"selected":{"faces":54}}),
        json!({"op":"set_material","object":"a","ok":true,"material":{"name":"w"},"assigned_faces":6}),
    ] {
        assert!(reply::is_echo(&l, &[]), "{l}");
    }
    for l in [
        json!({"op":"select","object":"a","ok":true,"selected":{"faces":1}}),
        json!({"op":"revolve","object":"v","ok":true,"new":["v"],"closed":false}),
        json!({"op":"set_material","object":"a","ok":true,"material":{"name":"w"},"assigned_faces":0}),
        json!({"op":"transform","object":"a","ok":true,"warnings":["moved nothing"]}),
        json!({"op":"query","object":"a","ok":true,"query":{}}),
        json!({"op":"undo","ok":true,"reverted":["transform a"]}),
        // Old ids are void: news.
        json!({"op":"boolean","object":"a","ok":true,"renumbered":true}),
    ] {
        assert!(!reply::is_echo(&l, &[]), "{l}");
    }
    // A name the summary had no room for is news.
    for l in [
        json!({"op":"create_primitive","object":"z","ok":true,"new":["z"]}),
        json!({"op":"delete_object","object":"z","ok":true,"deleted":["z"]}),
    ] {
        assert!(!reply::is_echo(&l, &["z".to_string()]), "{l}");
    }
}

#[test]
fn brief_summary_lists_changed_objects_and_rounds() {
    let mut s = Session::new();
    s.set_reply_mode(ReplyMode::Brief);
    let (r, _) = run(
        &mut s,
        &json!([
            {"op":"create_primitive","kind":"cube","name":"a","size":[1.2,0.3,2.7]},
            {"op":"create_primitive","kind":"cube","name":"b"},
            {"op":"transform","object":"a","target":"object","rotate_deg":[0,33,0]}
        ]),
    );
    assert_eq!(r["objects"].as_array().unwrap().len(), 2, "{r}");
    // Floats: 5 significant digits; whole ones as integers.
    let bbox = &r["objects"][0]["bbox"];
    assert_eq!(bbox[0][0], json!(-1.2385), "{r}");
    assert_eq!(bbox[0][1], json!(-0.15), "{r}");
    assert!(r.to_string().len() < 400, "{r}");
    // Reading or selecting changes no summary: no `objects`.
    let (r, _) = run(
        &mut s,
        &json!({"op":"query","object":"a","include":["bbox","volume"]}),
    );
    assert!(r.get("objects").is_none(), "{r}");
    let q = &r["result"]["query"];
    // 7 digits in a query payload (f32 data: 0.9720001).
    assert!((q["volume"].as_f64().unwrap() - 0.972).abs() < 1e-6, "{r}");
    assert_eq!(q["bbox"]["center"], json!([0, 0, 0]), "{r}");
    let (r, _) = run(
        &mut s,
        &json!([
            {"op":"select","object":"a","select":{"all":true}},
            {"op":"set_material","object":"b","name":"red","color":[1,0,0]},
            {"op":"transform","object":"b","translate":[0,1,0]}
        ]),
    );
    let objs = r["objects"].as_array().unwrap();
    assert_eq!(objs.len(), 1, "only b moved: {r}");
    assert_eq!(objs[0]["name"], "b");
    // Full replies keep every digit.
    let f = ok(
        &mut s,
        json!({"op":"query","object":"a","include":["bbox"],"reply":"full"}),
    );
    let x = f["result"]["query"]["bbox"]["min"][0].as_f64().unwrap();
    assert!(
        (x + 1.2385).abs() > 1e-6 && (x + 1.2385).abs() < 1e-4,
        "{f}"
    );
    // A turn in place changes the mesh, not the summary: still listed.
    let (r, _) = run(
        &mut s,
        &json!({"op":"transform","object":"b","target":"object","rotate_deg":[0,90,0],"pivot":"bbox_center"}),
    );
    assert_eq!(r["objects"][0]["name"], "b", "{r}");
    // A small part far from the origin keeps its size: the box is rounded
    // outwards to the digits of its extent, and a rounded large value is
    // not written as a whole number.
    let (r, _) = run(
        &mut s,
        &json!({"op":"create_primitive","kind":"cube","name":"far","size":[1.2,0.3,2.7],"center":[12345.67,0,0]}),
    );
    let bb = &r["objects"][0]["bbox"];
    let (lo, hi) = (bb[0][0].as_f64().unwrap(), bb[1][0].as_f64().unwrap());
    // f32 holds these to about 0.001.
    assert!(lo > 12345.06 && lo < 12345.08, "{r}");
    assert!(hi > 12346.26 && hi < 12346.28, "{r}");
    assert!(hi - lo > 1.19 && hi - lo < 1.21, "{r}");
    let (r, _) = run(
        &mut s,
        &json!({"op":"query","object":"far","include":["bbox"]}),
    );
    let q = &r["result"]["query"]["bbox"];
    let w = q["max"][0].as_f64().unwrap() - q["min"][0].as_f64().unwrap();
    assert!(w > 1.19 && w < 1.21, "{r}");
    assert!(q["center"][0].is_f64(), "{r}");
}

#[test]
fn brief_query_is_lean() {
    let mut s = Session::new();
    s.set_reply_mode(ReplyMode::Brief);
    // The summary carries the box: the query line leaves it out; counts
    // drop edges and id ranges without holes.
    let (r, _) = run(
        &mut s,
        &json!([
            {"op":"create_primitive","kind":"cube","name":"a"},
            {"op":"transform","object":"a","target":"object","translate":[0,1,0]},
            {"op":"query","object":"a","include":["counts","bbox","volume"]}
        ]),
    );
    let q = &r["results"][0]["query"];
    assert!(q.get("bbox").is_none(), "{r}");
    assert_eq!(
        q["counts"],
        json!({"vertices":8,"faces":6,"triangles":12,"shells":1,"boundary_loops":0}),
        "{r}"
    );
    assert_eq!(
        r["objects"][0]["bbox"],
        json!([[-0.5, 0.5, -0.5], [0.5, 1.5, 0.5]])
    );
    // A box that changed after the query stays in the query line.
    let (r, _) = run(
        &mut s,
        &json!([
            {"op":"query","object":"a","include":["bbox"]},
            {"op":"transform","object":"a","target":"object","translate":[0,1,0]}
        ]),
    );
    assert_eq!(
        r["results"][0]["query"]["bbox"]["min"][1],
        json!(0.5),
        "{r}"
    );
    // Without a summary entry (nothing changed) the box stays.
    let (r, _) = run(
        &mut s,
        &json!({"op":"query","object":"a","include":["bbox"]}),
    );
    assert!(r["result"]["query"]["bbox"].is_object(), "{r}");
    // Deleted ids leave holes: the id range comes back.
    let (r, _) = run(
        &mut s,
        &json!([
            {"op":"delete_faces","object":"a","faces":[0]},
            {"op":"query","object":"a","include":["counts"]}
        ]),
    );
    let c = &r["results"][0]["query"]["counts"];
    assert_eq!(c["face_slots"], 6, "{r}");
    assert_eq!(c["faces"], 5, "{r}");
    // Full replies keep every count.
    let f = ok(
        &mut s,
        json!({"op":"query","object":"a","include":["counts"],"reply":"full"}),
    );
    assert!(f["result"]["query"]["counts"]["edges"].is_number(), "{f}");
}

#[test]
fn brief_query_keeps_a_lone_bbox() {
    let mut s = Session::new();
    s.set_reply_mode(ReplyMode::Brief);
    let (r, _) = run(
        &mut s,
        &json!([
            {"op":"create_primitive","kind":"cube","name":"a"},
            {"op":"query","object":"a","include":["bbox"]}
        ]),
    );
    assert!(r["results"][0]["query"]["bbox"].is_object(), "{r}");
}

#[test]
fn scene_query_table() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"box","size":2}),
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"sheet"}),
    );
    // Default: bbox and closed per object, no object needed.
    let r = ok(&mut s, json!({"op":"query"}));
    let rows = r["result"]["query"]["scene"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{r}");
    assert_eq!(
        rows[0]["bbox"],
        json!([[-1.0, -1.0, -1.0], [1.0, 1.0, 1.0]])
    );
    assert_eq!(rows[1]["closed"], false);
    let r = ok(
        &mut s,
        json!({"op":"query","objects":"*","include":["volume","closed","counts","validate"]}),
    );
    let rows = &r["result"]["query"]["scene"];
    assert_eq!(rows[0]["volume"], 8.0, "{r}");
    assert_eq!(rows[0]["tris"], 12, "{r}");
    assert_eq!(rows[0]["valid"], true, "{r}");
    assert!(rows[1].get("volume").is_none(), "open: no volume: {r}");
    // A list of names; an unknown name fails; per-object detail needs one object.
    let r = ok(&mut s, json!({"op":"query","objects":["sheet"]}));
    assert_eq!(r["result"]["query"]["scene"][0]["name"], "sheet");
    let (e, _) = run(&mut s, &json!({"op":"query","objects":["nope"]}));
    assert_eq!(e["error"]["code"], "unknown_object", "{e}");
    let (e, _) = run(
        &mut s,
        &json!({"op":"query","objects":"*","include":["faces"]}),
    );
    assert_eq!(e["error"]["field"], "include", "{e}");
    let (e, _) = run(&mut s, &json!({"op":"query","object":"box","objects":"*"}));
    assert_eq!(e["error"]["field"], "objects", "{e}");
    // The old listing.
    let r = ok(&mut s, json!({"op":"query","include":["objects"]}));
    assert!(r["result"]["query"]["objects"].is_array(), "{r}");
    // Brief: rows rounded, capped at 32 with a marker.
    for i in 0..40 {
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"cube","name":format!("c{i}"),"center":[i as f32 * 1.1, 0, 0]}),
        );
    }
    let (r, _) = run(&mut s, &json!({"op":"query","reply":"brief"}));
    let q = &r["result"]["query"];
    assert_eq!(q["scene"].as_array().unwrap().len(), BRIEF_MAX_ITEMS, "{r}");
    assert_eq!(
        q["brief_truncated"]["truncated"],
        42 - BRIEF_MAX_ITEMS,
        "{r}"
    );
}

#[test]
fn revolve_profile_closed_by_repeating_its_start() {
    let mut s = Session::new();
    let r = ok(
        &mut s,
        json!({"op":"revolve","name":"ring","profile":[[15,0],[45,0],[45,10],[15,10],[15,0]],"segments":16}),
    );
    let w = r["result"]["warnings"][0].as_str().unwrap();
    assert!(w.contains("read as closed"), "{r}");
    let q = ok(
        &mut s,
        json!({"op":"query","object":"ring","include":["closed"]}),
    );
    assert_eq!(q["result"]["query"]["closed"], true, "{q}");
    // A solid outline back to its start on the axis: the repeat is dropped
    // and the profile stays open, axis to axis.
    let r = ok(
        &mut s,
        json!({"op":"revolve","name":"puck","profile":[[0,0],[1,0],[1,1],[0,1],[0,0]],"segments":16}),
    );
    let w = r["result"]["warnings"][0].as_str().unwrap();
    assert!(w.contains("axis to axis"), "{r}");
    let q = ok(
        &mut s,
        json!({"op":"query","object":"puck","include":["volume"]}),
    );
    assert_eq!(q["result"]["query"]["closed"], true, "{q}");
    assert!(
        q["result"]["query"]["volume"].as_f64().unwrap() > 3.0,
        "{q}"
    );
    // An explicit closed: false is left alone (the old error).
    let (e, _) = run(
        &mut s,
        &json!({"op":"revolve","profile":[[15,0],[45,0],[45,10],[15,10],[15,0]],"closed":false}),
    );
    assert_eq!(e["ok"], false, "{e}");
    assert!(
        e["error"]["message"]
            .as_str()
            .unwrap()
            .contains("same point"),
        "{e}"
    );
}

#[test]
fn brief_query_boxes_round_like_the_summary() {
    // f32 sums such as 0.15 + 0.75 = 0.9000001 used to show in a brief
    // query (7 digits) while the summary (5 digits) read 0.9.
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"rail","size":[4.1,0.08,0.04],"center":[2.0,0.3,0.07]}),
    );
    for i in 0..3 {
        ok(
            &mut s,
            json!({"op":"transform","object":"rail","translate":[0.1, 0.2, 0.0]}),
        );
        let _ = i;
    }
    let (r, _) = run(
        &mut s,
        &json!([
            {"op":"query","objects":"*","include":["bbox"],"reply":"brief"},
            {"op":"query","object":"rail","include":["bbox","counts"],"reply":"brief"},
            {"op":"transform","object":"rail","translate":[0,0,0],"reply":"brief"}
        ]),
    );
    let row = &r["results"][0]["query"]["scene"][0]["bbox"];
    assert_eq!(row, &json!([[0.25, 0.86, 0.05], [4.35, 0.94, 0.09]]), "{r}");
    // The summary carries the same box.
    assert_eq!(&r["objects"][0]["bbox"], row, "{r}");
    // One object's box: corners, centre and size to the same decimals.
    let (r, _) = run(
        &mut s,
        &json!({"op":"query","object":"rail","include":["bbox"],"reply":"brief"}),
    );
    let b = &r["result"]["query"]["bbox"];
    assert_eq!(b["min"], json!([0.25, 0.86, 0.05]), "{r}");
    assert_eq!(b["max"], json!([4.35, 0.94, 0.09]), "{r}");
    assert_eq!(b["center"], json!([2.3, 0.9, 0.07]), "{r}");
    assert_eq!(b["size"], json!([4.1, 0.08, 0.04]), "{r}");
    // Full replies keep every digit.
    let r = ok(
        &mut s,
        json!({"op":"query","objects":"*","include":["bbox"]}),
    );
    let full = r["result"]["query"]["scene"][0]["bbox"].to_string();
    assert!(full.len() > row.to_string().len(), "{full}");
}
