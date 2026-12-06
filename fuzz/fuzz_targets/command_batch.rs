//! Arbitrary JSON command batches through `Session::apply_json`, with a small
//! face budget. Checked after every command: every object (cage and
//! modifier-evaluated) validates, has no NaN, and stays within `max_faces`
//! and `max_total_faces`; every reply is JSON with an `ok` flag. Then:
//! applying the whole array as one batch in a fresh session gives the same
//! objects and the same failing index (determinism, batch = sequence), and
//! `undo` + `redo` returns to the same objects.
#![no_main]

mod common;

use common::{check_session, snapshot};
use libfuzzer_sys::fuzz_target;
use meshforge::command::{Session, SessionOptions};
use serde_json::Value;

const MAX_COMMANDS: usize = 24;

fn session() -> Session {
    Session::with_options(SessionOptions {
        max_faces: 3000,
        max_total_faces: 9000,
        undo_memory_cap: 32 << 20,
        checkpoint_memory_cap: 32 << 20,
        ..Default::default()
    })
}

/// Commands that would raise the budget (or touch files) are dropped, and
/// hair commands asking for more than a fuzz-sized count (hair has its own
/// point cap, 32 Mi, too big to fill quickly).
/// A `bake_ao` small enough for a fuzz iteration: size, width and height
/// at most 64 (size given), samples at most 16 (given).
fn small_bake(m: &serde_json::Map<String, Value>) -> bool {
    let at_most = |k: &str, max: u64, required: bool| match m.get(k) {
        None => !required,
        Some(v) => v.as_u64().is_some_and(|x| x <= max),
    };
    at_most("size", 64, true)
        && at_most("width", 64, false)
        && at_most("height", 64, false)
        && at_most("samples", 16, true)
}

/// Commands that would raise the budget (or touch files) are dropped, and
/// bakes too big for one iteration.
fn allowed(v: &Value) -> bool {
    match v {
        Value::Object(m) => {
            let op = m.get("op").and_then(Value::as_str).unwrap_or("");
            let num = |k: &str| m.get(k).and_then(Value::as_f64).unwrap_or(0.0);
            let hair_ok = !op.starts_with("hair_")
                || (num("count") <= 20_000.0 && num("density") <= 20_000.0 && num("points") <= 64.0);
            op != "set_limits" && hair_ok && !m.contains_key("path") && m.values().all(allowed)
            op != "set_limits"
                && (op != "bake_ao" || small_bake(m))
                && !m.contains_key("path")
                && m.values().all(allowed)
        }
        Value::Array(a) => a.iter().all(allowed),
        _ => true,
    }
}

fn reply_ok(s: &str) -> Option<bool> {
    let v: Value =
        serde_json::from_str(s).unwrap_or_else(|e| panic!("reply is not JSON ({e}): {s}"));
    let ok = v.get("ok").and_then(Value::as_bool);
    assert!(ok.is_some(), "reply has no ok flag: {s}");
    ok
}

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let cmds: Vec<Value> = match serde_json::from_str::<Value>(text) {
        Ok(Value::Array(a)) => a,
        Ok(v @ Value::Object(_)) => vec![v],
        Ok(_) | Err(_) => {
            // The parse error path must still answer with JSON.
            let mut s = session();
            assert_eq!(reply_ok(&s.apply_json(text)), Some(false));
            return;
        }
    };
    // Each element must be one command (a nested array would be a batch of
    // its own when sent alone).
    if cmds.len() > MAX_COMMANDS || !cmds.iter().all(|c| c.is_object() && allowed(c)) {
        return;
    }

    // One command at a time, checking after each.
    let mut a = session();
    let mut failed = None;
    for (i, c) in cmds.iter().enumerate() {
        let r = a.apply_json(&c.to_string());
        let ok = reply_ok(&r).unwrap();
        check_session(
            &a,
            &format!(
                "after command {i} ({})",
                c.get("op").unwrap_or(&Value::Null)
            ),
        );
        if !ok && failed.is_none() {
            failed = Some(i);
            break;
        }
    }

    // The same commands as one array: same objects, same failing index.
    let mut b = session();
    let r = b.apply_json(&Value::Array(cmds.clone()).to_string());
    let v: Value = serde_json::from_str(&r).expect("batch reply is JSON");
    let bfail = v
        .get("failed_index")
        .and_then(Value::as_u64)
        .map(|x| x as usize);
    assert_eq!(
        bfail, failed,
        "batch failed at a different index than the sequence: {r}"
    );
    assert!(
        snapshot(&a) == snapshot(&b),
        "batch and sequence give different objects"
    );

    // undo + redo is the identity.
    let before = snapshot(&a);
    if reply_ok(&a.apply_json(r#"{"op":"undo"}"#)) == Some(true) {
        check_session(&a, "after undo");
        if reply_ok(&a.apply_json(r#"{"op":"redo"}"#)) == Some(true) {
            check_session(&a, "after redo");
            assert!(snapshot(&a) == before, "undo + redo changed the objects");
        }
    }
});
