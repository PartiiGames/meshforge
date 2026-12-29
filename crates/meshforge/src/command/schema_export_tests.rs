//! Checks the generated JSON Schema and GBNF grammar against every example
//! in `docs/command-api.md` and every schema example, with a small
//! hand-rolled JSON Schema checker (only the keywords the generator emits;
//! an unknown keyword fails the test) and a small GBNF recognizer.

use super::*;
use crate::command::schema::{op_spec, ops_schema};
use crate::command::Command;
use std::collections::{BTreeSet, HashMap};

// ---------------------------------------------------------------------------
// JSON Schema checker
// ---------------------------------------------------------------------------

fn resolve<'a>(root: &'a Value, r: &str) -> &'a Value {
    let path = r.strip_prefix("#/").expect("local $ref");
    path.split('/').fold(root, |v, k| &v[k])
}

/// Errors of `v` against `s` (empty = valid).
fn check(root: &Value, s: &Value, v: &Value, at: &str, errs: &mut Vec<String>) {
    let Some(m) = s.as_object() else {
        panic!("schema at {at} is not an object: {s}")
    };
    for k in m.keys() {
        assert!(
            matches!(
                k.as_str(),
                "$ref"
                    | "anyOf"
                    | "oneOf"
                    | "const"
                    | "enum"
                    | "type"
                    | "minimum"
                    | "maximum"
                    | "exclusiveMinimum"
                    | "items"
                    | "minItems"
                    | "maxItems"
                    | "properties"
                    | "required"
                    | "additionalProperties"
                    | "description"
                    | "default"
                    | "title"
                    | "$schema"
                    | "$defs"
            ),
            "the checker does not know keyword '{k}'"
        );
    }
    if let Some(r) = m.get("$ref").and_then(Value::as_str) {
        check(root, resolve(root, r), v, at, errs);
    }
    for (k, one) in [("anyOf", false), ("oneOf", true)] {
        if let Some(list) = m.get(k).and_then(Value::as_array) {
            let ok = list
                .iter()
                .filter(|b| {
                    let mut e = Vec::new();
                    check(root, b, v, at, &mut e);
                    e.is_empty()
                })
                .count();
            if ok == 0 || (one && ok > 1) {
                errs.push(format!("{at}: {ok} of {k} match"));
            }
        }
    }
    if let Some(c) = m.get("const") {
        if c != v {
            errs.push(format!("{at}: {v} != const {c}"));
        }
    }
    if let Some(e) = m.get("enum").and_then(Value::as_array) {
        if !e.contains(v) {
            errs.push(format!("{at}: {v} not in enum"));
        }
    }
    if let Some(t) = m.get("type").and_then(Value::as_str) {
        let ok = match t {
            "string" => v.is_string(),
            "number" => v.is_number(),
            "integer" => v.as_i64().is_some() || v.as_u64().is_some(),
            "boolean" => v.is_boolean(),
            "array" => v.is_array(),
            "object" => v.is_object(),
            t => panic!("type {t}"),
        };
        if !ok {
            errs.push(format!("{at}: {v} is not {t}"));
            return;
        }
    }
    if let Some(x) = v.as_f64() {
        if m.get("minimum")
            .and_then(Value::as_f64)
            .is_some_and(|lo| x < lo)
        {
            errs.push(format!("{at}: {x} below minimum"));
        }
        if m.get("exclusiveMinimum")
            .and_then(Value::as_f64)
            .is_some_and(|lo| x <= lo)
        {
            errs.push(format!("{at}: {x} not above exclusiveMinimum"));
        }
        if m.get("maximum")
            .and_then(Value::as_f64)
            .is_some_and(|hi| x > hi)
        {
            errs.push(format!("{at}: {x} above maximum"));
        }
    }
    if let Some(a) = v.as_array() {
        if m.get("minItems")
            .and_then(Value::as_u64)
            .is_some_and(|n| (a.len() as u64) < n)
        {
            errs.push(format!("{at}: too few items"));
        }
        if m.get("maxItems")
            .and_then(Value::as_u64)
            .is_some_and(|n| (a.len() as u64) > n)
        {
            errs.push(format!("{at}: too many items"));
        }
        if let Some(items) = m.get("items") {
            for (i, x) in a.iter().enumerate() {
                check(root, items, x, &format!("{at}/{i}"), errs);
            }
        }
    }
    if let Some(o) = v.as_object() {
        let props = m.get("properties").and_then(Value::as_object);
        for r in m
            .get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if !o.contains_key(r.as_str().unwrap()) {
                errs.push(format!("{at}: missing {r}"));
            }
        }
        for (k, x) in o {
            match props.and_then(|p| p.get(k)) {
                Some(ps) => check(root, ps, x, &format!("{at}/{k}"), errs),
                None if m.get("additionalProperties") == Some(&json!(false)) => {
                    errs.push(format!("{at}: unknown key {k}"))
                }
                None => {}
            }
        }
    }
}

fn valid(schema: &Value, v: &Value) -> Result<(), Vec<String>> {
    let mut e = Vec::new();
    check(schema, schema, v, "", &mut e);
    if e.is_empty() {
        Ok(())
    } else {
        Err(e)
    }
}

// ---------------------------------------------------------------------------
// GBNF recognizer (the subset the generator emits)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum Node {
    Lit(Vec<char>),
    Class(bool, Vec<(char, char)>),
    Ref(String),
    Seq(Vec<Node>),
    Alt(Vec<Node>),
    Opt(Box<Node>),
    Star(Box<Node>),
    Plus(Box<Node>),
}

struct P<'a> {
    s: &'a [char],
    i: usize,
}

impl P<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_whitespace() {
            self.i += 1;
        }
    }
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }
    fn esc(&mut self) -> char {
        let c = self.s[self.i];
        self.i += 1;
        match c {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            'x' => {
                let h: String = self.s[self.i..self.i + 2].iter().collect();
                self.i += 2;
                u8::from_str_radix(&h, 16).unwrap() as char
            }
            c => c,
        }
    }
    fn alt(&mut self) -> Node {
        let mut alts = vec![self.seq()];
        loop {
            self.ws();
            if self.peek() == Some('|') {
                self.i += 1;
                alts.push(self.seq());
            } else {
                break;
            }
        }
        if alts.len() == 1 {
            alts.pop().unwrap()
        } else {
            Node::Alt(alts)
        }
    }
    fn seq(&mut self) -> Node {
        let mut items = Vec::new();
        loop {
            self.ws();
            let n = match self.peek() {
                None | Some('|') | Some(')') => break,
                Some('"') => {
                    self.i += 1;
                    let mut v = Vec::new();
                    while self.s[self.i] != '"' {
                        if self.s[self.i] == '\\' {
                            self.i += 1;
                            v.push(self.esc());
                        } else {
                            v.push(self.s[self.i]);
                            self.i += 1;
                        }
                    }
                    self.i += 1;
                    Node::Lit(v)
                }
                Some('[') => {
                    self.i += 1;
                    let neg = self.peek() == Some('^');
                    if neg {
                        self.i += 1;
                    }
                    let mut ranges = Vec::new();
                    while self.s[self.i] != ']' {
                        let a = if self.s[self.i] == '\\' {
                            self.i += 1;
                            self.esc()
                        } else {
                            self.i += 1;
                            self.s[self.i - 1]
                        };
                        let b = if self.s[self.i] == '-' && self.s[self.i + 1] != ']' {
                            self.i += 1;
                            if self.s[self.i] == '\\' {
                                self.i += 1;
                                self.esc()
                            } else {
                                self.i += 1;
                                self.s[self.i - 1]
                            }
                        } else {
                            a
                        };
                        ranges.push((a, b));
                    }
                    self.i += 1;
                    Node::Class(neg, ranges)
                }
                Some('(') => {
                    self.i += 1;
                    let n = self.alt();
                    self.ws();
                    assert_eq!(self.peek(), Some(')'));
                    self.i += 1;
                    n
                }
                Some(c) if c.is_ascii_alphanumeric() || c == '-' => {
                    let st = self.i;
                    while self
                        .peek()
                        .is_some_and(|c| c.is_ascii_alphanumeric() || c == '-')
                    {
                        self.i += 1;
                    }
                    Node::Ref(self.s[st..self.i].iter().collect())
                }
                Some(c) => panic!("unexpected '{c}' in grammar"),
            };
            let n = match self.peek() {
                Some('?') => {
                    self.i += 1;
                    Node::Opt(Box::new(n))
                }
                Some('*') => {
                    self.i += 1;
                    Node::Star(Box::new(n))
                }
                Some('+') => {
                    self.i += 1;
                    Node::Plus(Box::new(n))
                }
                _ => n,
            };
            items.push(n);
        }
        Node::Seq(items)
    }
}

struct Grammar {
    rules: HashMap<String, Node>,
}

impl Grammar {
    fn parse(text: &str) -> Grammar {
        let mut rules = HashMap::new();
        for line in text
            .lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        {
            let (name, body) = line.split_once(" ::= ").expect("rule line");
            let chars: Vec<char> = body.chars().collect();
            let mut p = P { s: &chars, i: 0 };
            let n = p.alt();
            assert_eq!(p.i, chars.len(), "rule {name} not fully parsed");
            assert!(
                rules.insert(name.to_string(), n).is_none(),
                "rule {name} twice"
            );
        }
        Grammar { rules }
    }

    fn refs(n: &Node, out: &mut BTreeSet<String>) {
        match n {
            Node::Ref(r) => {
                out.insert(r.clone());
            }
            Node::Seq(v) | Node::Alt(v) => v.iter().for_each(|x| Self::refs(x, out)),
            Node::Opt(x) | Node::Star(x) | Node::Plus(x) => Self::refs(x, out),
            _ => {}
        }
    }

    /// End positions after matching `n` from `pos`.
    fn ends(
        &self,
        n: &Node,
        s: &[char],
        pos: usize,
        memo: &mut HashMap<(String, usize), BTreeSet<usize>>,
    ) -> BTreeSet<usize> {
        match n {
            Node::Lit(l) => {
                if s.len() >= pos + l.len() && s[pos..pos + l.len()] == l[..] {
                    BTreeSet::from([pos + l.len()])
                } else {
                    BTreeSet::new()
                }
            }
            Node::Class(neg, ranges) => match s.get(pos) {
                Some(&c) if ranges.iter().any(|&(a, b)| a <= c && c <= b) != *neg => {
                    BTreeSet::from([pos + 1])
                }
                _ => BTreeSet::new(),
            },
            Node::Ref(r) => {
                let key = (r.clone(), pos);
                if let Some(e) = memo.get(&key) {
                    return e.clone();
                }
                let rule = self.rules.get(r).unwrap_or_else(|| panic!("no rule {r}"));
                let e = self.ends(rule, s, pos, memo);
                memo.insert(key, e.clone());
                e
            }
            Node::Seq(items) => {
                let mut cur = BTreeSet::from([pos]);
                for it in items {
                    let mut next = BTreeSet::new();
                    for &p in &cur {
                        next.extend(self.ends(it, s, p, memo));
                    }
                    cur = next;
                    if cur.is_empty() {
                        break;
                    }
                }
                cur
            }
            Node::Alt(alts) => alts
                .iter()
                .flat_map(|a| self.ends(a, s, pos, memo))
                .collect(),
            Node::Opt(x) => {
                let mut e = self.ends(x, s, pos, memo);
                e.insert(pos);
                e
            }
            Node::Star(x) | Node::Plus(x) => {
                let mut all = BTreeSet::new();
                if matches!(n, Node::Star(_)) {
                    all.insert(pos);
                }
                let mut frontier = self.ends(x, s, pos, memo);
                while !frontier.is_empty() {
                    let fresh: BTreeSet<usize> = frontier
                        .iter()
                        .copied()
                        .filter(|p| !all.contains(p))
                        .collect();
                    all.extend(&fresh);
                    let mut next = BTreeSet::new();
                    for &p in &fresh {
                        next.extend(self.ends(x, s, p, memo).into_iter().filter(|&q| q > p));
                    }
                    frontier = next;
                }
                all
            }
        }
    }

    fn accepts(&self, text: &str) -> bool {
        let s: Vec<char> = text.chars().collect();
        let mut memo = HashMap::new();
        self.ends(&Node::Ref("root".into()), &s, 0, &mut memo)
            .contains(&s.len())
    }
}

// ---------------------------------------------------------------------------
// Canonical key order (what a grammar-constrained model emits)
// ---------------------------------------------------------------------------

fn canon_fields(fields: &[Field], v: &Value, lead: &[&str]) -> String {
    let o = v.as_object().expect("object");
    let mut parts = Vec::new();
    let mut used = BTreeSet::new();
    for k in lead {
        if let Some(x) = o.get(*k) {
            parts.push(format!("{}:{}", json!(k), x));
            used.insert(k.to_string());
        }
    }
    for f in fields {
        if let Some(x) = o.get(f.name) {
            parts.push(format!("{}:{}", json!(f.name), canon_value(f, f.ty, x)));
            used.insert(f.name.to_string());
        }
    }
    // Unknown keys go last, as given (the grammar must then reject).
    for (k, x) in o {
        if !used.contains(k) {
            parts.push(format!("{}:{}", json!(k), x));
        }
    }
    format!("{{{}}}", parts.join(","))
}

fn canon_modifier(v: &Value) -> String {
    let ty = v["type"].as_str().unwrap_or("");
    let fields: Vec<Field> = MODIFIER_TYPES
        .iter()
        .find(|m| m.ty == ty)
        .map(|m| m.fields.to_vec())
        .unwrap_or_default();
    let mut s = canon_fields(&fields, v, &["type"]);
    // "enabled" comes last in the grammar.
    if let Some(e) = v.get("enabled") {
        let needle = format!(",\"enabled\":{e}");
        s = s.replacen(&needle, "", 1);
        s.insert_str(s.len() - 1, &needle);
    }
    s
}

fn canon_value(f: &Field, ty: &str, v: &Value) -> String {
    match ty {
        "object" => canon_fields(f.children, v, &[]),
        "modifier" => canon_modifier(v),
        "modifier[]" => format!(
            "[{}]",
            v.as_array()
                .unwrap()
                .iter()
                .map(canon_modifier)
                .collect::<Vec<_>>()
                .join(",")
        ),
        "selector" | "edge_selector" => {
            let keys = if ty == "selector" {
                SELECTOR_KEYS
            } else {
                EDGE_SELECTOR_KEYS
            };
            let o = v.as_object().unwrap();
            match keys.iter().find(|k| o.contains_key(k.key)) {
                Some(k) => {
                    let kf = Field {
                        name: k.key,
                        ty: k.ty,
                        children: &[],
                        ..*f
                    };
                    let fields: Vec<Field> = std::iter::once(kf)
                        .chain(k.options.iter().copied())
                        .collect();
                    canon_fields(&fields, v, &[])
                }
                None => v.to_string(),
            }
        }
        "section[]" => format!(
            "[{}]",
            v.as_array()
                .unwrap()
                .iter()
                .map(|x| canon_fields(LOFT_SECTION_FIELDS, x, &[]))
                .collect::<Vec<_>>()
                .join(",")
        ),
        "joint[]" => format!(
            "[{}]",
            v.as_array()
                .unwrap()
                .iter()
                .map(|x| canon_fields(JOINT_FIELDS, x, &[]))
                .collect::<Vec<_>>()
                .join(",")
        ),
        "surface_point[]" => format!(
            "[{}]",
            v.as_array()
                .unwrap()
                .iter()
                .map(|x| canon_fields(crate::command::schema::SURFACE_POINT_FIELDS, x, &[]))
                .collect::<Vec<_>>()
                .join(",")
        ),
        "collider_motion[]" => format!(
            "[{}]",
            v.as_array()
                .unwrap()
                .iter()
                .map(|x| canon_fields(crate::command::schema::COLLIDER_MOTION_FIELDS, x, &[]))
                .collect::<Vec<_>>()
                .join(",")
        ),
        "cloth_region[]" => format!(
            "[{}]",
            v.as_array()
                .unwrap()
                .iter()
                .map(|x| canon_fields(crate::command::schema::CLOTH_REGION_FIELDS, x, &[]))
                .collect::<Vec<_>>()
                .join(",")
        ),
        "cloth_target_region[]" => format!(
            "[{}]",
            v.as_array()
                .unwrap()
                .iter()
                .map(|x| canon_fields(crate::command::schema::CLOTH_TARGET_REGION_FIELDS, x, &[]))
                .collect::<Vec<_>>()
                .join(",")
        ),
        "lattice_point[]" => format!(
            "[{}]",
            v.as_array()
                .unwrap()
                .iter()
                .map(|x| canon_fields(crate::command::schema::LATTICE_POINT_FIELDS, x, &[]))
                .collect::<Vec<_>>()
                .join(",")
        ),
        "spline[]" => format!(
            "[{}]",
            v.as_array()
                .unwrap()
                .iter()
                .map(|x| canon_fields(crate::command::schema::SPLINE_FIELDS, x, &[]))
                .collect::<Vec<_>>()
                .join(",")
        ),
        "curve_point[]" => format!(
            "[{}]",
            v.as_array()
                .unwrap()
                .iter()
                .map(|x| canon_fields(crate::command::schema::CURVE_POINT_FIELDS, x, &[]))
                .collect::<Vec<_>>()
                .join(",")
        ),
        "joint transforms" => format!(
            "{{{}}}",
            v.as_object()
                .unwrap()
                .iter()
                .map(|(k, x)| format!(
                    "{}:{}",
                    json!(k),
                    canon_fields(crate::command::schema::TRS_FIELDS, x, &[])
                ))
                .collect::<Vec<_>>()
                .join(",")
        ),
        "motion_key[]" => format!(
            "[{}]",
            v.as_array()
                .unwrap()
                .iter()
                .map(|x| canon_fields(crate::command::schema::MOTION_KEY_FIELDS, x, &[]))
                .collect::<Vec<_>>()
                .join(",")
        ),
        "light[]" => format!(
            "[{}]",
            v.as_array()
                .unwrap()
                .iter()
                .map(|x| canon_fields(crate::command::schema::LIGHT_FIELDS, x, &[]))
                .collect::<Vec<_>>()
                .join(",")
        ),
        t if t.starts_with('{') => {
            let kv = inline_object_fields(t).unwrap();
            let o = v.as_object().unwrap();
            let parts: Vec<String> = kv
                .iter()
                .filter_map(|(k, _)| o.get(k).map(|x| format!("{}:{}", json!(k), x)))
                .collect();
            format!("{{{}}}", parts.join(","))
        }
        _ => v.to_string(),
    }
}

fn canon_command(v: &Value) -> String {
    let op = v["op"].as_str().unwrap_or("");
    let spec = op_spec(op).unwrap_or_else(|| panic!("no spec for {op}"));
    let fields: Vec<Field> = spec.fields.iter().chain(COMMON_FIELDS).copied().collect();
    canon_fields(&fields, v, &["op"])
}

fn canon(v: &Value) -> String {
    match v {
        Value::Array(a) => format!(
            "[{}]",
            a.iter().map(canon_command).collect::<Vec<_>>().join(",")
        ),
        v => canon_command(v),
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

fn doc_examples() -> Vec<Value> {
    let doc = include_str!("../../../../docs/command-api.md");
    let mut out = Vec::new();
    let mut cur: Option<String> = None;
    for line in doc.lines() {
        match (&mut cur, line.trim_end()) {
            (None, "```json") => cur = Some(String::new()),
            (Some(c), "```") => {
                out.push(serde_json::from_str(c).unwrap_or_else(|e| panic!("{e}: {c}")));
                cur = None;
            }
            (Some(c), l) => {
                c.push_str(l);
                c.push('\n');
            }
            _ => {}
        }
    }
    out
}

/// Examples whose ops this build has (feature-gated ops are left out of
/// both exports).
fn runnable(v: &Value) -> bool {
    let ok = |c: &Value| {
        c["op"]
            .as_str()
            .is_some_and(|op| unavailable_feature(op).is_none())
    };
    match v {
        Value::Array(a) => a.iter().all(ok),
        c => ok(c),
    }
}

fn examples() -> Vec<Value> {
    let mut all = doc_examples();
    for s in available_ops() {
        all.push(serde_json::from_str(s.example).unwrap());
    }
    for m in MODIFIER_TYPES {
        let ex: Value = serde_json::from_str(m.example).unwrap();
        all.push(json!({"op":"add_modifier","object":"x","modifier":ex}));
    }
    for k in SELECTOR_KEYS {
        let ex: Value = serde_json::from_str(k.example).unwrap();
        all.push(json!({"op":"select","object":"x","select":ex}));
    }
    for k in EDGE_SELECTOR_KEYS {
        let ex: Value = serde_json::from_str(k.example).unwrap();
        all.push(json!({"op":"bevel","object":"x","select":ex,"width":0.01}));
    }
    all.into_iter().filter(runnable).collect()
}

#[test]
fn json_schema_validates_every_doc_example() {
    let schema = json_schema();
    let ex = examples();
    assert!(ex.len() > 60, "{} examples", ex.len());
    for v in &ex {
        if let Err(e) = valid(&schema, v) {
            panic!("{v} does not validate: {e:?}");
        }
    }
}

#[test]
fn json_schema_rejects_bad_commands() {
    let schema = json_schema();
    for bad in [
        json!({"op":"extrude","object":"a","distanse":0.2}),
        json!({"op":"extrude","object":"a"}),
        json!({"op":"extrud","object":"a","distance":1}),
        json!({"op":"create_primitive","kind":"cube","segments":2}),
        json!({"op":"create_primitive","kind":"blob"}),
        json!({"op":"create_primitive","kind":"cube","size":0}),
        json!({"op":"add_modifier","object":"a","modifier":{"type":"array","count":0}}),
        json!({"op":"add_modifier","object":"a","modifier":{"type":"warp"}}),
        json!({"op":"select","object":"a","select":{"all":true,"grow":1}}),
        json!({"op":"select","object":"a","select":{"in_box":{"min":[0,0,0]}}}),
        json!({"op":"checkpoint"}),
        json!({"op":"query","object":"a","reply":"short"}),
        json!([{"op":"undo"},{"op":"redo","steps":0}]),
    ] {
        assert!(valid(&schema, &bad).is_err(), "{bad} should be invalid");
    }
    // ... and the parser agrees on the parse-level ones.
    for bad in [
        json!({"op":"extrude","object":"a","distanse":0.2}),
        json!({"op":"extrude","object":"a"}),
        json!({"op":"create_primitive","kind":"blob"}),
    ] {
        assert!(serde_json::from_value::<Command>(bad).is_err());
    }
}

#[test]
fn json_schema_matches_ops_schema() {
    let s = json_schema();
    let full = ops_schema();
    let branches = s["$defs"]["command"]["oneOf"].as_array().unwrap();
    let ops: Vec<&str> = full["ops"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["op"].as_str().unwrap())
        .collect();
    assert_eq!(branches.len(), ops.len());
    for (b, op) in branches.iter().zip(&ops) {
        let names: Vec<&str> = std::iter::once(*op)
            .chain(crate::command::schema::op_aliases(op))
            .collect();
        let op_schema = &b["properties"]["op"];
        if names.len() == 1 {
            assert_eq!(op_schema["const"], *op);
        } else {
            assert_eq!(op_schema["enum"], json!(names), "{op}");
        }
        let spec = op_spec(op).unwrap();
        let mut keys: Vec<&str> = b["properties"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort();
        let mut want: Vec<&str> = spec
            .fields
            .iter()
            .chain(COMMON_FIELDS)
            .map(|f| f.name)
            .chain(["op"])
            .collect();
        want.sort();
        assert_eq!(keys, want, "{op}");
    }
}

#[test]
fn gbnf_is_well_formed_and_accepts_every_doc_example() {
    let text = gbnf();
    let g = Grammar::parse(&text);
    let mut used = BTreeSet::new();
    for n in g.rules.values() {
        Grammar::refs(n, &mut used);
    }
    for r in &used {
        assert!(g.rules.contains_key(r), "rule {r} is used but not defined");
    }
    for name in g.rules.keys() {
        assert!(
            name == "root" || used.contains(name),
            "rule {name} is never used"
        );
    }
    for v in examples() {
        let c = canon(&v);
        assert!(g.accepts(&c), "grammar rejects {c}");
    }
    // Whitespace between tokens is fine.
    assert!(g.accepts("{ \"op\" : \"undo\" , \"steps\" : 2 }"));
}

#[test]
fn gbnf_rejects_bad_commands() {
    let g = Grammar::parse(&gbnf());
    for bad in [
        r#"{"op":"extrude","object":"a","distanse":0.2}"#,
        r#"{"op":"extrude","object":"a"}"#,
        r#"{"op":"extrud","object":"a","distance":1}"#,
        r#"{"op":"create_primitive","kind":"blob"}"#,
        r#"{"op":"create_primitive","kind":"cube","size":"big"}"#,
        r#"{"op":"add_modifier","object":"a","modifier":{"type":"warp"}}"#,
        r#"{"op":"select","object":"a","select":{"all":true,"grow":1}}"#,
        r#"{"op":"checkpoint"}"#,
        r#"{"op":"query","object":"a","reply":"short"}"#,
        r#"{"op":"undo","steps":1,}"#,
    ] {
        assert!(!g.accepts(bad), "grammar accepts {bad}");
    }
}

/// Sizes of the exports. Tokens are an estimate (bytes / 4). Run with
/// `--nocapture` to print the table.
#[test]
fn schema_sizes() {
    let tok = |n: usize| n / 4;
    let ops_json = ops_schema().to_string().len();
    let js = json_schema().to_string().len();
    let gb = gbnf().len();
    println!("| export | bytes | tokens (est.) |");
    println!("| ops_schema JSON | {ops_json} | {} |", tok(ops_json));
    println!("| JSON Schema | {js} | {} |", tok(js));
    println!("| GBNF | {gb} | {} |", tok(gb));
    println!("| op | JSON Schema bytes | tokens (est.) | GBNF bytes | tokens (est.) |");
    let mut sum = (0, 0);
    for (op, a, b) in per_op_sizes() {
        println!("| {op} | {a} | {} | {b} | {} |", tok(a), tok(b));
        sum.0 += a;
        sum.1 += b;
    }
    println!(
        "| all ops | {} | {} | {} | {} |",
        sum.0,
        tok(sum.0),
        sum.1,
        tok(sum.1)
    );
    assert!(sum.0 <= js && sum.1 <= gb);
}

/// The loft section keys the exports use are exactly the parser's.
#[test]
fn loft_section_fields_match_the_parser() {
    use crate::command::types::LoftSectionArg;
    let full: Value =
        json!({"points":[[0,0],[1,0],[0,1]],"y":1,"offset":[0,0,0],"scale":[1,2],"rotate_deg":5});
    let keys: Vec<&str> = full
        .as_object()
        .unwrap()
        .keys()
        .map(|k| k.as_str())
        .collect();
    let mut names: Vec<&str> = LOFT_SECTION_FIELDS.iter().map(|f| f.name).collect();
    let mut sorted_keys = keys.clone();
    sorted_keys.sort();
    names.sort();
    assert_eq!(names, sorted_keys);
    serde_json::from_value::<LoftSectionArg>(full).expect("every listed key parses");
    assert!(serde_json::from_value::<LoftSectionArg>(json!({"bogus":1})).is_err());
}

/// Every alias the exports accept parses as its op, the op's summary
/// mentions it, and op_spec resolves it.
#[test]
fn op_aliases_match_the_parser() {
    use crate::command::schema::OP_ALIASES;
    for (alias, op) in OP_ALIASES {
        if unavailable_feature(op).is_some() {
            continue;
        }
        let spec = op_spec(op).unwrap_or_else(|| panic!("alias {alias} -> unknown op {op}"));
        assert!(
            spec.summary.contains(alias),
            "{op}'s summary should name its alias {alias}"
        );
        assert_eq!(op_spec(alias).map(|s| s.op), Some(*op));
        let mut ex: Value = serde_json::from_str(spec.example).unwrap();
        ex["op"] = json!(alias);
        let cmd: Command = serde_json::from_value(ex.clone())
            .unwrap_or_else(|e| panic!("{ex} does not parse: {e}"));
        let back = serde_json::to_value(&cmd).unwrap();
        assert_eq!(back["op"], *op, "alias {alias}");
        assert!(valid(&json_schema(), &ex).is_ok(), "{ex}");
    }
}

/// The skeleton joint keys the exports use are exactly the parser's.
#[test]
fn joint_fields_match_the_parser() {
    use crate::command::types::JointArg;
    let full: Value = json!({"name":"a","parent":"root","head":[0,0,0],"tail":[0,1,0]});
    let mut keys: Vec<&str> = full
        .as_object()
        .unwrap()
        .keys()
        .map(|k| k.as_str())
        .collect();
    let mut names: Vec<&str> = JOINT_FIELDS.iter().map(|f| f.name).collect();
    keys.sort();
    names.sort();
    assert_eq!(names, keys);
    serde_json::from_value::<JointArg>(full).expect("every listed key parses");
    let req: Vec<&str> = JOINT_FIELDS
        .iter()
        .filter(|f| f.required)
        .map(|f| f.name)
        .collect();
    assert_eq!(req, ["name", "head"]);
    assert!(serde_json::from_value::<JointArg>(json!({"name":"a"})).is_err());
    assert!(
        serde_json::from_value::<JointArg>(json!({"name":"a","head":[0,0,0],"bogus":1})).is_err()
    );
}
