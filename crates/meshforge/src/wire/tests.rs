//! The reader against the serde derive: the same values, the same refusals,
//! the same error texts, for every documented command and many damaged ones.
use super::{from_json, TaggedEnum};
use crate::command::schema::{MODIFIER_TYPES, OPS};
use crate::command::Command;
use crate::modifiers::ModifierKind;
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

/// Reads `v` as `T` both ways; true if it was accepted.
fn check<T>(v: &Value) -> bool
where
    T: TaggedEnum + Debug + for<'de> Deserialize<'de>,
{
    let derive = text(T::deserialize(v));
    assert_eq!(text(from_json::<T>(v)), derive, "{v}");
    derive.0
}

fn check_all(v: &Value) -> bool {
    let c = check::<Command>(v);
    each_object(v, &mut |o| {
        if o.contains_key("type") {
            check::<ModifierKind>(&Value::Object(o.clone()));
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
            json!(null),
            json!(true),
            json!(0),
            json!(1),
            json!(-1),
            json!(2.5),
            json!(-0.0),
            json!(1e300),
            json!(u64::MAX),
            json!(i64::MIN),
            json!(4294967296u64),
            json!(1e20),
            json!(""),
            json!("x"),
            json!("cube"),
            json!([]),
            json!({}),
            json!([1, 2]),
            json!([1, 2, 3]),
            json!([1, 2, 3, 4]),
            json!([here]),
            json!({ "x": here }),
            json!({"cube": null}),
            json!({"cube": {}}),
            json!({"cube": 1, "x": 2}),
        ] {
            put(x);
        }
        if let Value::String(s) = &here {
            for x in [
                json!({ s: null }),
                json!({ s: {} }),
                json!({ s: [] }),
                json!({ s: 1 }),
            ] {
                put(x);
            }
        }
        if let Value::Array(a) = &here {
            put(json!(a[..a.len().saturating_sub(1)]));
            put(json!(a
                .iter()
                .cloned()
                .chain([json!(1)])
                .collect::<Vec<_>>()));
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
            let list: Vec<&Value> = tag
                .map(|t| &m[t])
                .into_iter()
                .chain(rest.map(|(_, v)| v))
                .collect();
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
        json!(null),
        json!(3),
        json!("undo"),
        json!([]),
        json!({}),
        json!([null]),
        json!(["undo"]),
        json!(["undo", 3]),
        json!(["undo", 3, 4]),
        json!(["list_checkpoints"]),
        json!(["list_checkpoints", 1]),
        json!([5]),
        json!({"op": 5}),
        json!({"op": null}),
        json!({"op": "nope", "x": 1}),
        json!({"op": "undo", "steps": 1, "more": 2}),
        json!(["create_primitive", "cube"]),
        json!(["create_primitive"]),
        json!({"type": 0, "direction": [0, 0, -1]}),
        json!([0, [0, 0, -1]]),
        json!({"type": 99}),
        json!({"type": -1}),
        json!({"type": "sun"}),
        json!({"op":"bake_lightmap","objects":["a"],"lights":[{"type":0,"direction":[0,0,-1]}]}),
        json!({"op":"bake_lightmap","objects":["a"],"lights":[{"type":99}]}),
        json!({"op":"bake_lightmap","objects":["a"],"lights":[["sun",[0,0,-1]]]}),
        json!({"op":"bake_lightmap","objects":["a"],"lights":[[1,[0,0,-1],5,[1,1,1],7]]}),
    ] {
        check::<Command>(&v);
        check::<ModifierKind>(&v);
    }
    for number in [
        "18446744073709551615",
        "18446744073709551616",
        "-9223372036854775808",
        "-9223372036854775809",
        "123456789012345678901234567890",
        "1.0",
        "-0",
        "-0.0",
        "1e-400",
        "3.4028235677973366e38",
        "1e300",
        "16777217",
    ] {
        for s in [
            format!(r#"{{"op":"undo","steps":{number}}}"#),
            format!(r#"{{"op":"extrude","object":"a","distance":{number}}}"#),
            format!(r#"{{"op":{number}}}"#),
        ] {
            check::<Command>(&serde_json::from_str(&s).unwrap());
        }
    }
}

/// The names in an "unknown field" refusal, in the order of the fields: the
/// order in which a list gives them.
fn field_order(e: &str) -> Option<Vec<String>> {
    let (_, names) = e.split_once("unknown field `no such field`, ")?;
    Some(
        names
            .split('`')
            .skip(1)
            .step_by(2)
            .map(String::from)
            .collect(),
    )
}

/// `v` with each object that is read as a struct turned into the list of its
/// fields, cut at every length and with one element too many; `null` stands
/// for fields the object leaves out.
fn as_lists(v: &Value) -> Vec<Value> {
    let mut ps = Vec::new();
    places(v, &mut Vec::new(), &mut ps);
    let mut out = Vec::new();
    for p in &ps {
        let Value::Object(m) = v.pointer(p).unwrap() else {
            continue;
        };
        let put = |x: Value| {
            let mut w = v.clone();
            *w.pointer_mut(p).unwrap() = x;
            w
        };
        let mut odd = m.clone();
        odd.insert("no such field".into(), json!(1));
        let Err(e) = Command::deserialize(&put(json!(odd))) else {
            continue;
        };
        let Some(names) = field_order(&e.to_string()) else {
            continue;
        };
        let tag = ["op", "type"].into_iter().find(|t| m.contains_key(*t));
        let head: Vec<Value> = tag.map(|t| m[t].clone()).into_iter().collect();
        let fields = names.iter().filter(|n| Some(n.as_str()) != tag);
        let list: Vec<Value> = head
            .into_iter()
            .chain(fields.map(|n| m.get(n).cloned().unwrap_or(Value::Null)))
            .collect();
        for n in 0..=list.len() {
            out.push(put(json!(list[..n])));
        }
        for more in [1, 2] {
            let mut long = list.clone();
            long.extend(vec![json!(7); more]);
            out.push(put(json!(long)));
        }
        // An element that is refused, last or not, with fields still to come.
        for i in 0..list.len() {
            for bad in [
                json!({}),
                json!([]),
                json!([[]]),
                json!({"no such field": 1}),
            ] {
                let mut w = list.clone();
                w[i] = bad;
                out.push(put(json!(w[..=i])));
                out.push(put(json!(w)));
            }
        }
    }
    out
}

/// A list of a struct's fields goes through the reader for objects
/// (`visit_listed`): cut anywhere it must say what the derive's reader for
/// lists says.
#[test]
fn lists_of_every_length_read_alike() {
    let (mut n, mut accepted, mut short, mut long) = (0, 0, 0, 0);
    for v in &corpus() {
        for w in &as_lists(v) {
            n += 1;
            // Debug builds take a sample.
            if cfg!(debug_assertions) && n % 7 != 0 {
                continue;
            }
            accepted += check_all(w) as usize;
            if let Err(e) = from_json::<Command>(w) {
                let e = e.to_string();
                short += (e.starts_with("invalid length") && e.contains(" with ")) as usize;
                long += e.contains(" in sequence") as usize;
            }
        }
    }
    println!("{n} lists, {accepted} accepted, {short} too short, {long} too long");
    assert!(
        accepted > 100 && short > 100 && long > 100,
        "{accepted} {short} {long}"
    );
}

/// Every field of every op, as the schema lists them: left out, misspelt,
/// null and of each wrong type.
#[test]
fn every_field_of_every_op_damaged_reads_alike() {
    let mut n = 0;
    for spec in OPS {
        let good: Value = serde_json::from_str(spec.example).unwrap();
        let mut put = |change: &dyn Fn(&mut serde_json::Map<String, Value>)| {
            let mut w = good.clone();
            change(w.as_object_mut().unwrap());
            check::<Command>(&w);
            n += 1;
        };
        put(&|m| {
            m.insert("no such field".into(), json!(1));
        });
        put(&|m| m.retain(|k, _| k == "op"));
        for f in spec.fields {
            put(&|m| {
                m.remove(f.name);
            });
            put(&|m| {
                let v = m.remove(f.name).unwrap_or(Value::Null);
                m.insert(format!("{}x", f.name), v);
            });
            for x in [
                json!(null),
                json!(true),
                json!(3),
                json!(-2.5),
                json!("no such value"),
                json!([]),
                json!(["x", null]),
                json!([[1]]),
                json!({}),
                json!({"no such field": 1}),
            ] {
                put(&|m| {
                    m.insert(f.name.into(), x.clone());
                });
            }
        }
    }
    println!("{n} commands");
    assert!(n > 10_000, "{n}");
}

/// A nested struct that misses a field named like a later field of the
/// command: the error is the nested one's, not "list too short".
#[test]
fn a_nested_missing_field_is_not_the_outer_one() {
    #[derive(Debug, PartialEq, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Inner {
        a: u32,
        name: u32,
    }
    crate::wire::tagged_enum! {
    tag = "op", remote = "Outer", cfg(all());
    #[derive(Debug, PartialEq, Deserialize)]
    #[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
    pub enum Outer {
        Two { inner: Inner, name: u32 },
        One { name: u32 },
        Empty {},
    }
    }
    for (v, says) in [
        (json!(["two", {"a": 1}]), "missing field `name`"),
        (json!(["two", {"a": 1}, 2]), "missing field `name`"),
        (
            json!(["two", [1]]),
            "invalid length 1, expected struct Inner with 2 elements",
        ),
        (
            json!(["two", [1, 2]]),
            "invalid length 1, expected struct variant Outer::Two with 2 elements",
        ),
        (
            json!(["two"]),
            "invalid length 0, expected struct variant Outer::Two with 2 elements",
        ),
        (
            json!(["one"]),
            "invalid length 0, expected struct variant Outer::One with 1 element",
        ),
        (
            json!(["one", 1, 2]),
            "invalid length 2, expected 1 element in sequence",
        ),
        (
            json!(["empty", 1]),
            "invalid length 1, expected 0 elements in sequence",
        ),
    ] {
        assert_eq!(text(from_json::<Outer>(&v)), (false, says.into()), "{v}");
        assert_eq!(text(Outer::deserialize(&v)), (false, says.into()), "{v}");
    }
    for v in [json!(["two", [1, 2], 3]), json!(["empty"])] {
        assert_eq!(
            from_json::<Outer>(&v).unwrap(),
            Outer::deserialize(&v).unwrap()
        );
    }
}

/// Every variant of every `tagged_enum!` is written with the key its reader
/// looks for (the two are given separately) and reads back the same, with the
/// derive too.
#[test]
fn every_variant_round_trips() {
    fn all<T>(objects: &[Value])
    where
        T: TaggedEnum + serde::Serialize + Debug + for<'de> Deserialize<'de>,
    {
        // The names, from the refusal of an unknown one.
        let nope = from_json::<T>(&json!({T::TAG: "no such name"}))
            .unwrap_err()
            .to_string();
        let names: Vec<&str> = nope.split('`').skip(3).step_by(2).collect();
        assert!(names.len() > 1, "{nope}");
        let good: Vec<&Value> = objects
            .iter()
            .filter(|o| from_json::<T>(o).is_ok())
            .collect();
        for name in names {
            // An example of it, or its defaults, or (an alias) an example of
            // the variant it stands for.
            let mut named = good.iter().map(|o| {
                let mut o = (*o).clone();
                o[T::TAG] = json!(name);
                o
            });
            let v = good
                .iter()
                .find(|o| o[T::TAG] == name)
                .map(|o| (*o).clone())
                .or_else(|| Some(json!({T::TAG: name})).filter(|o| from_json::<T>(o).is_ok()))
                .or_else(|| named.find(|o| from_json::<T>(o).is_ok()))
                .unwrap_or_else(|| panic!("no example of {} {name}", T::TAG));
            let x = from_json::<T>(&v).unwrap();
            let w = serde_json::to_value(&x).unwrap();
            assert!(w[T::TAG].is_string(), "{w}");
            let same = format!("{x:?}");
            assert_eq!(format!("{:?}", from_json::<T>(&w).unwrap()), same);
            assert_eq!(format!("{:?}", T::deserialize(&w).unwrap()), same);
        }
    }
    let mut objects = Vec::new();
    for v in corpus() {
        each_object(&v, &mut |o| objects.push(Value::Object(o.clone())));
    }
    all::<Command>(&objects);
    all::<ModifierKind>(&objects);
}

/// A number past `f64` is refused through a session, never infinity: by the
/// JSON parser, or with serde_json's "arbitrary_precision" by the reader.
#[test]
fn numbers_past_f64_are_refused() {
    let mut s = crate::command::Session::new();
    for (cmd, ok) in [
        (
            r#"{"op":"create_primitive","kind":"cube","name":"a"}"#,
            true,
        ),
        (
            r#"{"op":"extrude","object":"a","distance":1e400,"faces":[0]}"#,
            false,
        ),
        (
            r#"{"op":"extrude","object":"a","distance":-1e400,"faces":[0]}"#,
            false,
        ),
        (
            r#"{"op":"transform","object":"a","translate":[0,1e400,0]}"#,
            false,
        ),
        (
            r#"{"op":"extrude","object":"a","distance":0.5,"faces":[0]}"#,
            true,
        ),
    ] {
        let r = s.apply_json(cmd);
        assert_eq!(r.starts_with(r#"{"ok":true"#), ok, "{cmd}: {r}");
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
