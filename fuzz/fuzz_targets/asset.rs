//! `asset` through the command API: a random kind with random fields (some
//! of them for another kind, some out of range), then an edit on one of its
//! part tags. Checks: a built asset is closed and its face count is the
//! budget's prediction; it stands on y = 0 below `center` (no turn) within
//! its size; every failure carries a hint; the session invariants (valid,
//! finite, within budget) hold after every command; the same command in a
//! fresh session builds the same mesh (determinism).
#![no_main]

mod common;

use common::{check_session, is_closed, Bytes};
use libfuzzer_sys::fuzz_target;
use meshforge::command::{Command, Session, SessionOptions};
use serde_json::{json, Value};

const KINDS: [&str; 16] = [
    "chair",
    "table",
    "barrel",
    "crate",
    "house",
    "fence",
    "lamp_post",
    "potion_bottle",
    "sword",
    "axe",
    "shield",
    "stool",
    "staircase",
    "bridge",
    "tree",
    "rock",
];
const TAGS: [&str; 45] = [
    "seat",
    "legs",
    "backrest",
    "arms",
    "tabletop",
    "apron",
    "body",
    "lid",
    "hoops",
    "frame",
    "braces",
    "walls",
    "roof",
    "door",
    "windows",
    "chimney",
    "posts",
    "rails",
    "pickets",
    "base",
    "pole",
    "lamp",
    "lamp_cap",
    "bottle",
    "liquid",
    "cork",
    "blade",
    "guard",
    "grip",
    "pommel",
    "handle",
    "head",
    "board",
    "boss",
    "rim",
    "rungs",
    "treads",
    "stringers",
    "handrails",
    "planks",
    "beams",
    "trunk",
    "branches",
    "leaves",
    "rocks",
];
// (plus two that no asset makes, below)
const OTHER_TAGS: [&str; 2] = ["side", "nope"];

fn asset(b: &mut Bytes) -> Value {
    let kind = KINDS[b.below(KINDS.len())];
    let mut c = json!({"op": "asset", "kind": kind});
    let flags = b.u16() as u32 | (b.u16() as u32) << 16;
    let f = |i: u32| flags & (1 << i) != 0;
    if f(0) {
        c["size"] = json!([
            b.f32_in(-0.1, 12.0),
            b.f32_in(-0.1, 12.0),
            b.f32_in(-0.1, 12.0)
        ]);
    }
    if f(1) {
        c["center"] = json!([
            b.f32_in(-5.0, 5.0),
            b.f32_in(-5.0, 5.0),
            b.f32_in(-5.0, 5.0)
        ]);
    }
    if f(2) {
        c["rotate_deg"] = json!(b.f32_in(-400.0, 400.0));
    }
    if f(3) {
        c["segments"] = json!(b.below(140));
    }
    if f(4) {
        c["seat_height"] = json!(b.f32_in(-0.2, 2.0));
    }
    if f(5) {
        c["back"] = json!(b.bool());
    }
    if f(6) {
        c["arms"] = json!(b.bool());
    }
    if f(7) {
        c["shape"] = json!(["rect", "round", "heater", "cone"][b.below(4)]);
    }
    if f(8) {
        c["apron"] = json!(b.bool());
    }
    if f(9) {
        c["hoops"] = json!(b.below(11));
    }
    if f(10) {
        c["bulge"] = json!(b.f32_in(-0.1, 0.7));
    }
    if f(11) {
        c["braces"] = json!(b.bool());
    }
    if f(12) {
        c["floors"] = json!(b.below(6));
    }
    if f(13) {
        c["roof"] = json!(["gable", "hip", "flat"][b.below(3)]);
    }
    if f(14) {
        c["windows"] = json!(b.below(11));
    }
    if f(15) {
        c["door"] = json!(b.bool());
        c["chimney"] = json!(b.bool());
    }
    if f(16) {
        c["panels"] = json!(b.below(36));
    }
    if f(17) {
        c["pickets"] = json!(b.below(19));
    }
    if f(18) {
        c["fill"] = json!(b.f32_in(-0.1, 1.2));
    }
    if f(19) {
        c["double"] = json!(b.bool());
    }
    if f(20) {
        c["legs"] = json!(b.below(9));
    }
    if f(21) {
        c["rungs"] = json!(b.bool());
    }
    if f(22) {
        c["steps"] = json!(b.below(70));
    }
    if f(23) {
        c["rails"] = json!(b.bool());
    }
    if f(24) {
        c["arch"] = json!(b.f32_in(-0.1, 1.0));
    }
    if f(25) {
        c["crowns"] = json!(b.below(11));
    }
    if f(26) {
        c["pieces"] = json!(b.below(9));
    }
    if f(27) {
        c["seed"] = json!((b.u16() as u32).wrapping_mul(65599));
    }
    c
}

fn bbox(m: &meshforge::Mesh) -> ([f32; 3], [f32; 3]) {
    let mut lo = [f32::MAX; 3];
    let mut hi = [f32::MIN; 3];
    for v in m.vertices() {
        let p = m.position(v);
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    (lo, hi)
}

fuzz_target!(|data: &[u8]| {
    let mut b = Bytes::new(data);
    let mut s = Session::with_options(SessionOptions {
        max_faces: 4000,
        max_total_faces: 12000,
        ..Default::default()
    });
    let rounds = 1 + b.below(3);
    for _ in 0..rounds {
        let v = asset(&mut b);
        let Ok(cmd) = serde_json::from_value::<Command>(v.clone()) else {
            continue;
        };
        let pred = s.predict_faces(&cmd);
        match s.apply(cmd.clone()) {
            Ok(r) => {
                let name = r.object.clone().expect("asset result names its object");
                let m = s.object(&name).expect("created object exists").mesh.clone();
                assert!(is_closed(&m), "{v}: asset has boundary edges");
                assert_eq!(pred, Some(m.num_faces() as u64), "{v}: prediction");
                let (lo, hi) = bbox(&m);
                let c = v.get("center").map_or([0.0; 3], |c| {
                    [0, 1, 2].map(|k| c[k].as_f64().unwrap() as f32)
                });
                assert!(
                    (lo[1] - c[1]).abs() <= 1e-4 * (1.0 + c[1].abs()),
                    "{v}: not grounded {lo:?}"
                );
                if v.get("rotate_deg").is_none() {
                    if let Some(sz) = v.get("size") {
                        for k in [0, 2] {
                            let want = sz[k].as_f64().unwrap() as f32;
                            assert!(
                                hi[k] - lo[k] <= want * (1.0 + 1e-4) + 1e-4,
                                "{v}: wider than size"
                            );
                        }
                    }
                }
                // Same command, fresh session: same mesh.
                let mut s2 = Session::new();
                // (A fresh session may name it differently: `chair` vs `chair.1`.)
                let r2 = s2.apply(cmd).expect("rebuilds");
                let name2 = r2.object.expect("rebuilt object named");
                let m2 = &s2.object(&name2).expect("rebuilt").mesh;
                let pa: Vec<_> = m.vertices().map(|x| m.position(x)).collect();
                let pb: Vec<_> = m2.vertices().map(|x| m2.position(x)).collect();
                assert_eq!(pa, pb, "{v}: not deterministic");
                check_session(&s, &v.to_string());
                let i = b.below(TAGS.len() + OTHER_TAGS.len());
                let tag = if i < TAGS.len() {
                    TAGS[i]
                } else {
                    OTHER_TAGS[i - TAGS.len()]
                };
                let edits = [
                    json!({"op":"select","object":name,"select":{"tag":tag}}),
                    json!({"op":"transform","object":name,"translate":[0.0, b.f32_in(-0.5, 0.5), 0.0],"scale":b.f32_in(0.2, 2.0)}),
                ];
                for e in edits {
                    let out = s.apply_json(&e.to_string());
                    let rv: Value = serde_json::from_str(&out).expect("reply is JSON");
                    assert!(rv.get("ok").is_some_and(Value::is_boolean), "{out}");
                    check_session(&s, &e.to_string());
                }
            }
            Err(e) => {
                let j = meshforge::command::error_json(&e);
                assert!(
                    j.get("hint")
                        .is_some_and(|h| !h.as_str().unwrap_or("").is_empty()),
                    "error without hint: {j}"
                );
                check_session(&s, "after an error");
            }
        }
    }
});
