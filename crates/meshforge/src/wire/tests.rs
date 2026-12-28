//! The reader against the serde derive it replaces: the same values, the same
//! refusals, the same error texts, for every documented command and many
//! damaged ones.
use super::{from_json, DerivedReader, TaggedEnum};
use crate::command::schema::{MODIFIER_TYPES, OPS};
use crate::command::{Command, LightArg};
use crate::modifiers::ModifierKind;
use crate::texture::Pattern;
use serde::Deserialize;
use serde_json::{json, Value};
use std::fmt::Debug;

/// Debug text of the value (exact for floats) or the error's text.
fn text<T: Debug, E: std::fmt::Display>(r: Result<T, E>) -> (bool, String) {
    match r {
        Ok(v) => (true, format!("{v:?}")),
        Err(e) => (false, e.to_string()),
    }
}

/// Reads `v` as `T` in every way there is; true if it was accepted.
fn check<T>(v: &Value) -> bool
where
    T: TaggedEnum + DerivedReader + Debug + for<'de> Deserialize<'de>,
{
    let old = text(T::derived(v));
    assert_eq!(text(from_json::<T>(v)), old, "from_json: {v}");
    assert_eq!(text(T::deserialize(v)), old, "&Value: {v}");
    check_text::<T>(&v.to_string());
    old.0
}

/// The same from text, where a repeated key is still seen and errors carry a
/// line and column.
fn check_text<T>(s: &str) -> (bool, String)
where
    T: DerivedReader + Debug + for<'de> Deserialize<'de>,
{
    let old = text(T::derived(&mut serde_json::Deserializer::from_str(s)));
    let new = text(T::deserialize(&mut serde_json::Deserializer::from_str(s)));
    assert_eq!(new, old, "text: {s}");
    old
}

fn check_all(v: &Value) -> bool {
    let c = check::<Command>(v);
    each_object(v, &mut |o| {
        if o.contains_key("type") {
            let o = Value::Object(o.clone());
            check::<ModifierKind>(&o);
            check::<LightArg>(&o);
            check::<Pattern>(&o);
        }
    });
    c
}

fn each_object(v: &Value, f: &mut impl FnMut(&serde_json::Map<String, Value>)) {
    match v {
        Value::Object(m) => {
            f(m);
            m.values().for_each(|v| each_object(v, f));
        }
        Value::Array(a) => a.iter().for_each(|v| each_object(v, f)),
        _ => {}
    }
}

fn corpus() -> Vec<Value> {
    let mut out: Vec<Value> = OPS
        .iter()
        .map(|o| serde_json::from_str(o.example).unwrap())
        .collect();
    for m in MODIFIER_TYPES {
        let m: Value = serde_json::from_str(m.example).unwrap();
        out.push(json!({"op":"add_modifier","object":"x","modifier":m}));
    }
    let mut block: Option<String> = None;
    for line in include_str!("../../../../docs/command-api.md").lines() {
        match (&mut block, line.trim_end()) {
            (None, "```json") => block = Some(String::new()),
            (Some(b), "```") => {
                match serde_json::from_str(b).unwrap() {
                    Value::Array(a) => out.extend(a),
                    v => out.push(v),
                }
                block = None;
            }
            (Some(b), l) => *b += l,
            _ => {}
        }
    }
    out.push(json!({"op":"bake_lightmap","objects":["a"],"lights":[
        {"type":"sun","direction":[0,0,-1],"strength":2},
        {"type":"point","position":[1,2,3.5],"color":[1,0.5,0]}]}));
    for c in &mut out {
        // The session takes this key out before it reads the command.
        c.as_object_mut().unwrap().remove("reply");
    }
    out
}

/// Every place in `v`, as the keys and indices that lead to it.
fn places(v: &Value, at: &mut Vec<String>, out: &mut Vec<String>) {
    out.push(at.iter().map(|k| format!("/{k}")).collect());
    let mut go = |k: String, v: &Value| {
        at.push(k);
        places(v, at, out);
        at.pop();
    };
    match v {
        Value::Object(m) => m.iter().for_each(|(k, v)| go(k.clone(), v)),
        // Long lists: the ends stand for the rest.
        Value::Array(a) => {
            for i in 0..a.len() {
                if i < 2 || i + 1 == a.len() {
                    go(i.to_string(), &a[i]);
                }
            }
        }
        _ => {}
    }
}

fn damaged(v: &Value) -> Vec<Value> {
    let mut ps = Vec::new();
    places(v, &mut Vec::new(), &mut ps);
    let mut out = Vec::new();
    for p in &ps {
        let here = v.pointer(p).unwrap().clone();
        let mut put = |x: Value| {
            let mut w = v.clone();
            *w.pointer_mut(p).unwrap() = x;
            out.push(w);
        };
        for x in [
            json!(null), json!(true), json!(0), json!(1), json!(-1), json!(2.5), json!(-0.0),
            json!(1e300), json!(u64::MAX), json!(i64::MIN), json!(4294967296u64), json!(1e20),
            json!(""), json!("x"), json!("cube"), json!([]), json!({}), json!([1, 2]),
            json!([1, 2, 3]), json!([1, 2, 3, 4]), json!([here]), json!({ "x": here }),
            json!({"cube": null}), json!({"cube": {}}), json!({"cube": 1, "x": 2}),
        ] {
            put(x);
        }
        if let Value::String(s) = &here {
            for x in [json!({ s: null }), json!({ s: {} }), json!({ s: [] }), json!({ s: 1 })] {
                put(x);
            }
        }
        if let Value::Array(a) = &here {
            put(json!(a[..a.len().saturating_sub(1)]));
            put(json!(a.iter().cloned().chain([json!(1)]).collect::<Vec<_>>()));
        }
        if let Value::Object(m) = &here {
            for k in m.keys() {
                let mut w = m.clone();
                let x = w.remove(k).unwrap();
                put(json!(w));
                w.insert(format!("{k}_"), x);
                put(json!(w));
            }
            let mut w = m.clone();
            w.insert("unknown".into(), json!({"deep": [1]}));
            put(json!(w));
            // The fields as a list, the tag first.
            let tag = ["op", "type"].into_iter().find(|t| m.contains_key(*t));
            let rest = m.iter().filter(|(k, _)| Some(k.as_str()) != tag);
            let list: Vec<&Value> = tag.map(|t| &m[t]).into_iter().chain(rest.map(|(_, v)| v)).collect();
            put(json!(list));
        }
    }
    out
}

#[test]
fn reads_what_the_derive_reads() {
    let all = corpus();
    assert!(all.len() > 200, "{}", all.len());
    let (mut n, mut accepted) = (0, 0);
    for v in &all {
        assert!(check_all(v), "{v}");
        for (i, w) in damaged(v).iter().enumerate() {
            // Debug builds take a sample.
            if cfg!(debug_assertions) && (i + n) % 7 != 0 {
                continue;
            }
            n += 1;
            accepted += check_all(w) as usize;
        }
    }
    println!("{n} damaged commands, {accepted} accepted");
    assert!(accepted > n / 100 && accepted < n, "{accepted} of {n}");
}

#[test]
fn odd_forms_read_alike() {
    for v in [
        json!(null), json!(3), json!("undo"), json!([]), json!({}), json!([null]), json!(["undo"]),
        json!(["undo", 3]), json!(["undo", 3, 4]), json!(["list_checkpoints"]),
        json!(["list_checkpoints", 1]), json!([5]), json!({"op": 5}), json!({"op": null}),
        json!({"op": "nope", "x": 1}), json!({"op": "undo", "steps": 1, "more": 2}),
        json!(["create_primitive", "cube"]), json!(["create_primitive"]),
        json!({"type": 0, "direction": [0, 0, -1]}), json!([0, [0, 0, -1]]),
        json!({"type": 99}), json!({"type": -1}), json!({"type": "sun"}),
        json!({"op":"bake_lightmap","objects":["a"],"lights":[{"type":0,"direction":[0,0,-1]}]}),
        json!({"op":"bake_lightmap","objects":["a"],"lights":[{"type":99}]}),
        json!({"op":"bake_lightmap","objects":["a"],"lights":[["sun",[0,0,-1]]]}),
        json!({"op":"bake_lightmap","objects":["a"],"lights":[[1,[0,0,-1],5,[1,1,1],7]]}),
    ] {
        check::<Command>(&v);
        check::<ModifierKind>(&v);
        check::<LightArg>(&v);
        check::<Pattern>(&v);
    }
    // What only text can say: repeated keys, numbers past u64, broken JSON,
    // too much nesting.
    let deep = |n: usize| {
        format!(r#"{{"op":"select","object":"a","select":{}1{}}}"#, "[".repeat(n), "]".repeat(n))
    };
    let mut seen = Vec::new();
    for s in [
        r#"{"op":"undo","op":"undo"}"#,
        r#"{"op":"undo","op":"redo","steps":1}"#,
        r#"{"op":"undo","steps":1,"steps":2}"#,
        r#"{"steps":1,"steps":2,"op":"undo"}"#,
        r#"{"op":"undo","x":1,"x":2}"#,
        r#"{"op":"extrude","object":"a","distance":1,"distance":2}"#,
        r#"{"op":"undo","steps":18446744073709551616}"#,
        r#"{"op":"undo","steps":-9223372036854775809}"#,
        r#"{"op":"undo","steps":1.0}"#,
        r#"{"op":"extrude","object":"a","distance":123456789012345678901234567890}"#,
        r#"{"op":"extrude","object":"a","distance":1e-400}"#,
        r#"{"op":"extrude","object":"a","distance":1e400}"#,
        r#"{"op":"nope","steps":}"#,
        r#"{"op":"undo","steps":}"#,
        r#"{"op":"undo""#,
        r#"{"op":"undo"} trailing"#,
        r#"{"op":"und\u006f"}"#,
        r#"["undo",1"#,
        r#"{"type":"sun","type":"sun","direction":[0,0,1]}"#,
        r#"{"type":"sun","direction":[0,0,1],"direction":[0,0,1]}"#,
        &deep(20),
        &deep(200),
    ] {
        seen.push(check_text::<Command>(s));
        check_text::<ModifierKind>(s);
        check_text::<LightArg>(s);
        check_text::<Pattern>(s);
    }
    let errors: Vec<&str> = seen.iter().filter(|s| !s.0).map(|s| s.1.as_str()).collect();
    for want in ["duplicate field `op`", "duplicate field `steps`", "recursion limit exceeded"] {
        assert!(errors.iter().any(|e| e.contains(want)), "{want}: {errors:#?}");
    }
}

/// Written and read back.
#[test]
fn round_trips() {
    for v in corpus() {
        let c: Command = from_json(&v).unwrap();
        let w = serde_json::to_value(&c).unwrap();
        assert_eq!(from_json::<Command>(&w).unwrap(), c, "{w}");
    }
}
