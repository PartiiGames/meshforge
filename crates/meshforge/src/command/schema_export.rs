//! The command schema as JSON Schema (draft 2020-12) and as a GBNF grammar
//! (llama.cpp style, for constrained decoding). Both are generated from the
//! same tables as [`ops_schema`](super::schema::ops_schema) ([`OPS`],
//! [`MODIFIER_TYPES`], [`SELECTOR_KEYS`], [`COMMON_FIELDS`]), never written
//! by hand, so they cannot drift from the parser: the schema tests check
//! those tables against the deserializer, and the tests here check that
//! every example in `docs/command-api.md` validates against both.
//!
//! GBNF has no unordered key sets, so the grammar emits each object's keys
//! in the schema's field order (`op` first, then the fields as listed, then
//! `reply`); optional fields may be left out. Numeric ranges are in the JSON
//! Schema only (the grammar checks types, not bounds).

use super::schema::{
    op_aliases, Field, OpSpec, SelectorKey, COMMON_FIELDS, CONSTRAINT_FIELDS, EDGE_RULES, EDGE_SELECTOR_KEYS,
    CLOTH_REGION_FIELDS, CLOTH_TARGET_REGION_FIELDS, LATTICE_POINT_FIELDS, SPLINE_FIELDS, CURVE_POINT_FIELDS, COLLIDER_MOTION_FIELDS, JOINT_FIELDS, LIGHT_FIELDS, MOTION_KEY_FIELDS, LOFT_SECTION_FIELDS, TRS_FIELDS, SURFACE_POINT_FIELDS, MODIFIER_TYPES, OPS, SELECTOR_KEYS,
};
use super::types::unavailable_feature;
use serde_json::{json, Map, Value};

/// Ops this build can run, in schema order.
pub fn available_ops() -> impl Iterator<Item = &'static OpSpec> {
    OPS.iter().filter(|s| unavailable_feature(s.op).is_none())
}

/// The fields of an inline object type such as
/// `{"min":number[3],"max":number[3]}` (all required).
pub(crate) fn inline_object_fields(ty: &str) -> Option<Vec<(String, String)>> {
    let body = ty.strip_prefix('{')?.strip_suffix('}')?;
    body.split(',')
        .map(|kv| {
            let (k, t) = kv.split_once(':')?;
            Some((k.trim().trim_matches('"').to_string(), t.trim().to_string()))
        })
        .collect()
}

// ---------------------------------------------------------------------------
// JSON Schema
// ---------------------------------------------------------------------------

fn num(x: f64) -> Value {
    if x.fract() == 0.0 && x.abs() < 1e15 {
        json!(x as i64)
    } else {
        json!(x)
    }
}

/// Bounds of `f` on a numeric schema `m`.
fn bounds(m: &mut Map<String, Value>, f: &Field) {
    if let Some(r) = f.range {
        if let Some(x) = r.min {
            let k = if r.min_exclusive {
                "exclusiveMinimum"
            } else {
                "minimum"
            };
            m.insert(k.into(), num(x));
        }
        if let Some(x) = r.max {
            m.insert("maximum".into(), num(x));
        }
    }
}

fn scalar(ty: &str, f: &Field) -> Value {
    let mut m = Map::new();
    match ty {
        "number" => {
            m.insert("type".into(), json!("number"));
            bounds(&mut m, f);
        }
        "int" => {
            m.insert("type".into(), json!("integer"));
            m.insert("minimum".into(), json!(0));
            bounds(&mut m, f);
        }
        "string" | "base64" => {
            m.insert("type".into(), json!("string"));
            if !f.enum_values.is_empty() {
                m.insert("enum".into(), json!(f.enum_values));
            }
        }
        "bool" => {
            m.insert("type".into(), json!("boolean"));
        }
        _ => unreachable!("scalar {ty}"),
    }
    Value::Object(m)
}

fn array(items: Value, min: Option<usize>, max: Option<usize>) -> Value {
    let mut m = Map::new();
    m.insert("type".into(), json!("array"));
    m.insert("items".into(), items);
    if let Some(n) = min {
        m.insert("minItems".into(), json!(n));
    }
    if let Some(n) = max {
        m.insert("maxItems".into(), json!(n));
    }
    Value::Object(m)
}

fn object_schema(fields: &[Field], extra: &[(&str, Value)]) -> Value {
    let mut props = Map::new();
    let mut required: Vec<&str> = Vec::new();
    for (k, v) in extra {
        props.insert((*k).into(), v.clone());
        required.push(k);
    }
    for f in fields {
        props.insert(f.name.into(), field_schema(f));
        if f.required {
            required.push(f.name);
        }
    }
    json!({
        "type": "object",
        "properties": props,
        "required": required,
        "additionalProperties": false,
    })
}

/// A selector object's fields: its key (required) then its options. The
/// edge selector's `edges` key takes one of [`EDGE_RULES`].
fn selector_fields(k: &SelectorKey, edge: bool) -> Vec<Field> {
    let key = Field {
        name: k.key,
        ty: k.ty,
        required: true,
        default: None,
        range: None,
        enum_values: if edge && k.key == "edges" {
            EDGE_RULES
        } else {
            &[]
        },
        doc: k.doc,
        children: &[],
    };
    std::iter::once(key)
        .chain(k.options.iter().copied())
        .collect()
}

/// The schema of a value of type `ty` (from the [`TYPES`](super::schema::TYPES)
/// vocabulary) with the range and enum of `f`. Panics on a type it does not
/// know, so a new type cannot be emitted unchecked (the tests walk every
/// field).
fn type_schema(ty: &str, f: &Field) -> Value {
    let plain = Field { range: None, ..*f };
    match ty {
        "number" | "int" | "string" | "base64" | "bool" => scalar(ty, f),
        "number[3]" => array(scalar("number", f), Some(3), Some(3)),
        "number[]" => array(scalar("number", &plain), None, None),
        "number[4]" => array(scalar("number", &plain), Some(4), Some(4)),
        "number[3|4]" => array(scalar("number", f), Some(3), Some(4)),
        "number[3|4][]" => array(type_schema("number[3|4]", f), None, None),
        "int[]" => array(scalar("int", f), None, None),
        "int[2]" => array(scalar("int", f), Some(2), Some(2)),
        "int[3]" => array(scalar("int", f), Some(3), Some(3)),
        "string[]" => array(scalar("string", &plain), None, None),
        "string | string[]" => {
            json!({"anyOf": [scalar("string", &plain), type_schema("string[]", &plain)]})
        }
        "int[2][]" => array(type_schema("int[2]", f), None, None),
        "int[][2]" => array(type_schema("int[]", f), Some(2), Some(2)),
        "number[2]" => array(scalar("number", &plain), Some(2), Some(2)),
        "number[2][]" => array(type_schema("number[2]", &plain), None, None),
        "number[3][]" => array(type_schema("number[3]", &plain), None, None),
        "number | number[2]" => {
            json!({"anyOf": [scalar("number", f), type_schema("number[2]", &plain)]})
        }
        "section[]" => array(object_schema(LOFT_SECTION_FIELDS, &[]), None, None),
        "joint[]" => array(object_schema(JOINT_FIELDS, &[]), None, None),
        "surface_point[]" => array(object_schema(SURFACE_POINT_FIELDS, &[]), None, None),
        "light[]" => array(object_schema(LIGHT_FIELDS, &[]), None, None),
        "collider_motion[]" => array(object_schema(COLLIDER_MOTION_FIELDS, &[]), None, None),
        "motion_key[]" => array(object_schema(MOTION_KEY_FIELDS, &[]), None, None),
        "cloth_region[]" => array(object_schema(CLOTH_REGION_FIELDS, &[]), None, None),
        "cloth_target_region[]" => array(object_schema(CLOTH_TARGET_REGION_FIELDS, &[]), None, None),
        "lattice_point[]" => array(object_schema(LATTICE_POINT_FIELDS, &[]), None, None),
        "spline[]" => array(object_schema(SPLINE_FIELDS, &[]), None, None),
        "curve_point[]" => array(object_schema(CURVE_POINT_FIELDS, &[]), None, None),
        "number | number[3]" => {
            json!({"anyOf": [scalar("number", f), type_schema("number[3]", f)]})
        }
        "string | number[3]" => {
            json!({"anyOf": [scalar("string", f), type_schema("number[3]", &plain)]})
        }
        "object" => object_schema(f.children, &[]),
        "modifier" => json!({"$ref": "#/$defs/modifier"}),
        "modifier[]" => array(json!({"$ref": "#/$defs/modifier"}), None, None),
        "modifier keys" => json!({"type": "object"}),
        "recipe" => json!({"type": "object"}),
        "constraint" | "constraint keys" => json!({"$ref": "#/$defs/constraint"}),
        "joint limits" => json!({
            "type": "object",
            "additionalProperties": {
                "type": "object",
                "properties": {
                    "x": type_schema("number[2]", &plain),
                    "y": type_schema("number[2]", &plain),
                    "z": type_schema("number[2]", &plain),
                },
                "additionalProperties": false,
            },
        }),
        "sewing_pattern" => json!({"type": "object", "required": ["panels", "seams"]}),
        "band_shape" => json!({"type": "object", "minProperties": 1, "maxProperties": 1}),
        "joint rotations" => json!({
            "type": "object",
            "additionalProperties": type_schema("number[3]", &plain),
        }),
        "joint transforms" => json!({
            "type": "object",
            "additionalProperties": object_schema(TRS_FIELDS, &[]),
        }),
        "name weights" => json!({
            "type": "object",
            "additionalProperties": scalar("number", &plain),
        }),
        "selector" => json!({"$ref": "#/$defs/selector"}),
        "edge_selector" => json!({"$ref": "#/$defs/edge_selector"}),
        t if t.starts_with('{') => {
            let kv = inline_object_fields(t).unwrap_or_else(|| panic!("bad inline type {t}"));
            let mut props = Map::new();
            for (k, kt) in &kv {
                props.insert(k.clone(), type_schema(kt, &plain));
            }
            json!({
                "type": "object",
                "properties": props,
                "required": kv.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>(),
                "additionalProperties": false,
            })
        }
        t => panic!("schema_export: no JSON Schema for type '{t}'; add it to type_schema and gbnf"),
    }
}

fn field_schema(f: &Field) -> Value {
    let mut v = type_schema(f.ty, f);
    if let Value::Object(m) = &mut v {
        if !m.contains_key("$ref") {
            m.insert("description".into(), json!(f.doc));
            if let Some(d) = f
                .default
                .and_then(|d| serde_json::from_str::<Value>(d).ok())
            {
                m.insert("default".into(), d);
            }
        }
    }
    v
}

/// One op's schema, standalone: an object with `op` fixed, its fields and
/// [`COMMON_FIELDS`]; no other keys.
pub fn op_json_schema(spec: &OpSpec) -> Value {
    op_schema_with(spec, false)
}

/// `common_refs`: the [`COMMON_FIELDS`] as `$ref`s to `#/$defs/<name>`
/// (the whole schema defines them once).
fn op_schema_with(spec: &OpSpec, common_refs: bool) -> Value {
    let fields: Vec<Field> = if common_refs {
        spec.fields.to_vec()
    } else {
        spec.fields.iter().chain(COMMON_FIELDS).copied().collect()
    };
    // The op's name, or one of the aliases the parser accepts for it.
    let names: Vec<&str> = std::iter::once(spec.op)
        .chain(op_aliases(spec.op))
        .collect();
    let op = if names.len() == 1 {
        json!({"const": spec.op})
    } else {
        json!({"enum": names})
    };
    let mut v = object_schema(&fields, &[("op", op)]);
    if common_refs {
        for f in COMMON_FIELDS {
            v["properties"][f.name] = json!({"$ref": format!("#/$defs/{}", f.name)});
        }
    }
    v["title"] = json!(spec.op);
    v["description"] = json!(spec.summary);
    v
}

/// The whole command API as JSON Schema (draft 2020-12): one command
/// object or an array of them (a batch).
pub fn json_schema() -> Value {
    let modifiers: Vec<Value> = MODIFIER_TYPES
        .iter()
        .map(|m| {
            let enabled = Field {
                name: "enabled",
                ty: "bool",
                required: false,
                default: Some("true"),
                range: None,
                enum_values: &[],
                doc: "Run this modifier.",
                children: &[],
            };
            let fields: Vec<Field> = m.fields.iter().copied().chain([enabled]).collect();
            let mut v = object_schema(&fields, &[("type", json!({"const": m.ty}))]);
            v["description"] = json!(m.summary);
            v
        })
        .collect();
    let selectors = |keys: &[SelectorKey], edge: bool| -> Vec<Value> {
        keys.iter()
            .map(|k| object_schema(&selector_fields(k, edge), &[]))
            .collect()
    };
    let mut defs = json!({
        "command": {"oneOf": available_ops().map(|s| op_schema_with(s, true)).collect::<Vec<_>>()},
        "modifier": {"oneOf": modifiers},
        "constraint": object_schema(CONSTRAINT_FIELDS, &[]),
        "selector": {"oneOf": selectors(SELECTOR_KEYS, false)},
        "edge_selector": {"oneOf": selectors(EDGE_SELECTOR_KEYS, true)},
    });
    for f in COMMON_FIELDS {
        defs[f.name] = field_schema(f);
    }
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "meshforge command",
        "description": "One meshforge command, or an array of commands applied in order (a batch). Generated from meshforge::command::schema; every key not listed is an error.",
        "anyOf": [
            {"$ref": "#/$defs/command"},
            {"type": "array", "items": {"$ref": "#/$defs/command"}},
        ],
        "$defs": defs,
    })
}

// ---------------------------------------------------------------------------
// GBNF
// ---------------------------------------------------------------------------

/// GBNF rules being built: `(name, body)` in order of first use.
struct Gbnf {
    rules: Vec<(String, String)>,
}

fn lit(s: &str) -> String {
    // A GBNF literal: a JSON-quoted string inside a quoted terminal.
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `"\"name\""` as a GBNF terminal.
fn key(name: &str) -> String {
    lit(&format!("\"{name}\""))
}

fn rule_name(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect()
}

const PRIMITIVES: &[(&str, &str)] = &[
    ("ws", r#"[ \t\n]*"#),
    ("string", r#""\"" char* "\"""#),
    (
        "char",
        r#"[^"\\\x7F\x00-\x1F] | "\\" ( ["\\/bfnrt] | "u" hex hex hex hex )"#,
    ),
    ("hex", r#"[0-9a-fA-F]"#),
    ("int", r#""0" | [1-9] [0-9]*"#),
    (
        "number",
        r#""-"? ( "0" | [1-9] [0-9]* ) ( "." [0-9]+ )? ( [eE] [-+]? [0-9]+ )?"#,
    ),
    ("bool", r#""true" | "false""#),
    (
        "number3",
        r#""[" ws number ws "," ws number ws "," ws number ws "]""#,
    ),
    (
        "number4",
        r#""[" ws number ws "," ws number ws "," ws number ws "," ws number ws "]""#,
    ),
    (
        "number34",
        r#""[" ws number ws "," ws number ws "," ws number ( ws "," ws number )? ws "]""#,
    ),
    (
        "number34-list",
        r#""[" ws ( number34 ( ws "," ws number34 )* )? ws "]""#,
    ),
    ("int-list", r#""[" ws ( int ( ws "," ws int )* )? ws "]""#),
    ("number-list", r#""[" ws ( number ( ws "," ws number )* )? ws "]""#),
    ("number2", r#""[" ws number ws "," ws number ws "]""#),
    (
        "number2-list",
        r#""[" ws ( number2 ( ws "," ws number2 )* )? ws "]""#,
    ),
    (
        "number3-list",
        r#""[" ws ( number3 ( ws "," ws number3 )* )? ws "]""#,
    ),
    (
        "int-list-pair",
        r#""[" ws int-list ws "," ws int-list ws "]""#,
    ),
    ("int2", r#""[" ws int ws "," ws int ws "]""#),
    ("int3", r#""[" ws int ws "," ws int ws "," ws int ws "]""#),
    (
        "int2-list",
        r#""[" ws ( int2 ( ws "," ws int2 )* )? ws "]""#,
    ),
    (
        "string-list",
        r#""[" ws ( string ( ws "," ws string )* )? ws "]""#,
    ),
    (
        "value",
        r#"json-object | json-array | string | number | bool | "null""#,
    ),
    (
        "json-object",
        r#""{" ws ( string ws ":" ws value ( ws "," ws string ws ":" ws value )* )? ws "}""#,
    ),
    (
        "json-array",
        r#""[" ws ( value ( ws "," ws value )* )? ws "]""#,
    ),
];

/// A member of a generated object: its key, value rule, and whether it may
/// be left out.
struct Member {
    key: String,
    value: String,
    optional: bool,
}

impl Gbnf {
    /// Adds rule `name` once. Rules are shared by name (the same enum or
    /// object shape used by several ops), so a second add must have the same
    /// body: a name collision between different shapes is a bug here, not
    /// something to paper over by keeping the first body.
    fn add(&mut self, name: String, body: String) -> String {
        match self.rules.iter().find(|(n, _)| *n == name) {
            Some((_, old)) => assert_eq!(
                *old, body,
                "GBNF rule '{name}' generated twice with different bodies"
            ),
            None => self.rules.push((name.clone(), body)),
        }
        name
    }

    /// An object whose keys come in this order; optional ones may be left
    /// out (the first present key has no leading comma).
    fn object(&mut self, name: &str, members: &[Member]) -> String {
        let pair = |m: &Member| format!("{} ws \":\" ws {}", key(&m.key), m.value);
        // tail(i): members i.. each preceded by a comma.
        let mut tails: Vec<String> = vec![String::new(); members.len() + 1];
        for i in (0..members.len()).rev() {
            let m = &members[i];
            let item = format!("ws \",\" ws {}", pair(m));
            let item = if m.optional {
                format!("( {item} )?")
            } else {
                item
            };
            tails[i] = format!("{item} {}", tails[i + 1]).trim().to_string();
        }
        // head(i): the first present member is i or later.
        let mut alts: Vec<String> = Vec::new();
        for (i, m) in members.iter().enumerate() {
            alts.push(format!("{} {}", pair(m), tails[i + 1]).trim().to_string());
            if !m.optional {
                break;
            }
        }
        let all_optional = members.iter().all(|m| m.optional);
        let inner = if alts.is_empty() {
            String::new()
        } else if alts.len() == 1 && !all_optional {
            alts.remove(0)
        } else {
            let body = alts
                .iter()
                .map(|a| format!("( {a} )"))
                .collect::<Vec<_>>()
                .join(" | ");
            if all_optional {
                format!("( {body} )?")
            } else {
                format!("( {body} )")
            }
        };
        self.add(
            name.to_string(),
            format!("\"{{\" ws {inner} ws \"}}\"").replace("ws  ws", "ws"),
        )
    }

    fn enum_rule(&mut self, name: &str, values: &[&str]) -> String {
        let body = values
            .iter()
            .map(|v| lit(&format!("\"{v}\"")))
            .collect::<Vec<_>>()
            .join(" | ");
        self.add(name.to_string(), body)
    }

    /// The rule for a value of field `f` (in object `ctx`).
    fn value(&mut self, ctx: &str, f: &Field, ty: &str) -> String {
        let here = rule_name(&format!("{ctx}-{}", f.name));
        match ty {
            "string" | "base64" if !f.enum_values.is_empty() => {
                self.enum_rule(&here, f.enum_values)
            }
            "string" | "base64" => "string".into(),
            "number" => "number".into(),
            "int" => "int".into(),
            "bool" => "bool".into(),
            "number[3]" => "number3".into(),
            "number[]" => "number-list".into(),
            "number[4]" => "number4".into(),
            "number[3|4]" => "number34".into(),
            "number[3|4][]" => "number34-list".into(),
            "int[]" => "int-list".into(),
            "int[2]" => "int2".into(),
            "int[3]" => "int3".into(),
            "string[]" => "string-list".into(),
            "string | string[]" => self.add(here, "string | string-list".into()),
            "int[2][]" => "int2-list".into(),
            "int[][2]" => "int-list-pair".into(),
            "number[2]" => "number2".into(),
            "number[2][]" => "number2-list".into(),
            "number[3][]" => "number3-list".into(),
            "number | number[2]" => self.add(here, "number | number2".into()),
            "section[]" => {
                let members = self.members("section", LOFT_SECTION_FIELDS);
                let obj = self.object("section", &members);
                self.add(
                    "section-list".into(),
                    format!("\"[\" ws ( {obj} ( ws \",\" ws {obj} )* )? ws \"]\""),
                )
            }
            "surface_point[]" => {
                let members = self.members("surface-point", SURFACE_POINT_FIELDS);
                let obj = self.object("surface-point", &members);
                self.add(
                    "surface-point-list".into(),
                    format!("\"[\" ws ( {obj} ( ws \",\" ws {obj} )* )? ws \"]\""),
                )
            }
            "joint[]" => {
                let members = self.members("joint", JOINT_FIELDS);
                let obj = self.object("joint", &members);
                self.add(
                    "joint-list".into(),
                    format!("\"[\" ws ( {obj} ( ws \",\" ws {obj} )* )? ws \"]\""),
                )
            }
            "light[]" => {
                let members = self.members("light", LIGHT_FIELDS);
                let obj = self.object("light", &members);
                self.add(
                    "light-list".into(),
                    format!("\"[\" ws ( {obj} ( ws \",\" ws {obj} )* )? ws \"]\""),
                )
            }
            "collider_motion[]" => {
                let members = self.members("collider-motion", COLLIDER_MOTION_FIELDS);
                let obj = self.object("collider-motion", &members);
                self.add(
                    "collider-motion-list".into(),
                    format!("\"[\" ws ( {obj} ( ws \",\" ws {obj} )* )? ws \"]\""),
                )
            }
            "cloth_region[]" => {
                let members = self.members("cloth-region", CLOTH_REGION_FIELDS);
                let obj = self.object("cloth-region", &members);
                self.add(
                    "cloth-region-list".into(),
                    format!("\"[\" ws ( {obj} ( ws \",\" ws {obj} )* )? ws \"]\""),
                )
            }
            "cloth_target_region[]" => {
                let members = self.members("cloth-target-region", CLOTH_TARGET_REGION_FIELDS);
                let obj = self.object("cloth-target-region", &members);
                self.add(
                    "cloth-target-region-list".into(),
                    format!("\"[\" ws ( {obj} ( ws \",\" ws {obj} )* )? ws \"]\""),
                )
            }
            "lattice_point[]" => {
                let members = self.members("lattice-point", LATTICE_POINT_FIELDS);
                let obj = self.object("lattice-point", &members);
                self.add(
                    "lattice-point-list".into(),
                    format!("\"[\" ws ( {obj} ( ws \",\" ws {obj} )* )? ws \"]\""),
                )
            }
            "spline[]" => {
                let members = self.members("spline", SPLINE_FIELDS);
                let obj = self.object("spline", &members);
                self.add(
                    "spline-list".into(),
                    format!("\"[\" ws ( {obj} ( ws \",\" ws {obj} )* )? ws \"]\""),
                )
            }
            "curve_point[]" => {
                let members = self.members("curve-point", CURVE_POINT_FIELDS);
                let obj = self.object("curve-point", &members);
                self.add(
                    "curve-point-list".into(),
                    format!("\"[\" ws ( {obj} ( ws \",\" ws {obj} )* )? ws \"]\""),
                )
            }
            "motion_key[]" => {
                let members = self.members("motion-key", MOTION_KEY_FIELDS);
                let obj = self.object("motion-key", &members);
                self.add(
                    "motion-key-list".into(),
                    format!("\"[\" ws ( {obj} ( ws \",\" ws {obj} )* )? ws \"]\""),
                )
            }
            "number | number[3]" => self.add(here, "number | number3".into()),
            "string | number[3]" => {
                let s = if f.enum_values.is_empty() {
                    "string".to_string()
                } else {
                    self.enum_rule(&format!("{here}-name"), f.enum_values)
                };
                self.add(here, format!("{s} | number3"))
            }
            "object" => {
                let members = self.members(&here, f.children);
                self.object(&here, &members)
            }
            "modifier" => "modifier".into(),
            "modifier[]" => "modifier-list".into(),
            "modifier keys" | "recipe" | "sewing_pattern" | "band_shape" | "constraint"
            | "constraint keys" => "json-object".into(),
            "joint transforms" => {
                let members = self.members("trs", TRS_FIELDS);
                let obj = self.object("trs", &members);
                self.add(
                    "joint-transforms".into(),
                    format!(r#""{{" ws ( string ws ":" ws {obj} ( ws "," ws string ws ":" ws {obj} )* )? ws "}}""#),
                )
            }
            "name weights" => self.add(
                "name-weights".into(),
                r#""{" ws ( string ws ":" ws number ( ws "," ws string ws ":" ws number )* )? ws "}""#.into(),
            ),
            "joint rotations" => self.add(
                "joint-rotations".into(),
                r#""{" ws ( string ws ":" ws number3 ( ws "," ws string ws ":" ws number3 )* )? ws "}""#.into(),
            ),
            "selector" => "selector".into(),
            "edge_selector" => "edge-selector".into(),
            t if t.starts_with('{') => {
                let kv = inline_object_fields(t).unwrap_or_else(|| panic!("bad inline type {t}"));
                let members: Vec<Member> = kv
                    .iter()
                    .map(|(k, kt)| {
                        let sub = Field {
                            name: "",
                            ty: "",
                            required: true,
                            default: None,
                            range: None,
                            enum_values: &[],
                            doc: "",
                            children: &[],
                        };
                        Member {
                            key: k.clone(),
                            value: self.value(&format!("{here}-{k}"), &sub, kt),
                            optional: false,
                        }
                    })
                    .collect();
                self.object(&here, &members)
            }
            t => panic!(
                "schema_export: no GBNF for type '{t}'; add it to Gbnf::value and type_schema"
            ),
        }
    }

    fn members(&mut self, ctx: &str, fields: &[Field]) -> Vec<Member> {
        fields
            .iter()
            .map(|f| Member {
                key: f.name.into(),
                value: self.value(ctx, f, f.ty),
                optional: !f.required,
            })
            .collect()
    }
}

/// The rule name of op `op` in [`gbnf`].
pub fn gbnf_op_rule(op: &str) -> String {
    rule_name(&format!("cmd-{op}"))
}

/// The whole command API as a GBNF grammar (llama.cpp format). `root`
/// accepts one command or a JSON array of commands; keys come in the
/// schema's field order (see the module docs).
pub fn gbnf() -> String {
    let mut g = Gbnf { rules: Vec::new() };
    let ops: Vec<&OpSpec> = available_ops().collect();
    g.add(
        "root".into(),
        "command | \"[\" ws ( command ( ws \",\" ws command )* )? ws \"]\"".into(),
    );
    let names: Vec<String> = ops.iter().map(|s| gbnf_op_rule(s.op)).collect();
    g.add("command".into(), names.join(" | "));
    for s in &ops {
        let name = gbnf_op_rule(s.op);
        let mut members = vec![Member {
            key: "op".into(),
            value: format!(
                "( {} )",
                std::iter::once(s.op)
                    .chain(op_aliases(s.op))
                    .map(|n| lit(&format!("\"{n}\"")))
                    .collect::<Vec<_>>()
                    .join(" | ")
            ),
            optional: false,
        }];
        members.extend(g.members(&name, s.fields));
        // Shared rules for the keys every command takes.
        members.extend(g.members("common", COMMON_FIELDS));
        g.object(&name, &members);
    }
    let mods: Vec<String> = MODIFIER_TYPES
        .iter()
        .map(|m| rule_name(&format!("mod-{}", m.ty)))
        .collect();
    g.add("modifier".into(), mods.join(" | "));
    g.add(
        "modifier-list".into(),
        "\"[\" ws ( modifier ( ws \",\" ws modifier )* )? ws \"]\"".into(),
    );
    for m in MODIFIER_TYPES {
        let name = rule_name(&format!("mod-{}", m.ty));
        let mut members = vec![Member {
            key: "type".into(),
            value: lit(&format!("\"{}\"", m.ty)),
            optional: false,
        }];
        members.extend(g.members(&name, m.fields));
        members.push(Member {
            key: "enabled".into(),
            value: "bool".into(),
            optional: true,
        });
        g.object(&name, &members);
    }
    for (rule, prefix, keys, edge) in [
        ("selector", "sel", SELECTOR_KEYS, false),
        ("edge-selector", "esel", EDGE_SELECTOR_KEYS, true),
    ] {
        let names: Vec<String> = keys
            .iter()
            .map(|k| rule_name(&format!("{prefix}-{}", k.key)))
            .collect();
        g.add(rule.into(), names.join(" | "));
        for (k, name) in keys.iter().zip(names) {
            let members = g.members(&name, &selector_fields(k, edge));
            g.object(&name, &members);
        }
    }
    for (n, b) in PRIMITIVES {
        g.add((*n).into(), (*b).into());
    }
    let mut out = String::from(
        "# meshforge command grammar (GBNF, llama.cpp format), generated from\n\
         # meshforge::command::schema. Keys come in schema order; numeric ranges\n\
         # are checked by the JSON Schema and the API, not here.\n",
    );
    for (n, b) in &g.rules {
        out.push_str(&format!("{n} ::= {b}\n"));
    }
    out
}

/// Bytes each op takes in the JSON Schema (its `oneOf` branch) and in the
/// GBNF grammar (its own rules, without the shared primitives):
/// `(op, json_schema_bytes, gbnf_bytes)`.
pub fn per_op_sizes() -> Vec<(&'static str, usize, usize)> {
    let grammar = gbnf();
    available_ops()
        .map(|s| {
            let js = op_schema_with(s, true).to_string().len();
            let prefix = gbnf_op_rule(s.op);
            let gb: usize = grammar
                .lines()
                .filter(|l| {
                    l.split(" ::= ")
                        .next()
                        .is_some_and(|n| n == prefix || n.starts_with(&format!("{prefix}-")))
                })
                .map(|l| l.len() + 1)
                .sum();
            (s.op, js, gb)
        })
        .collect()
}

#[cfg(test)]
#[path = "schema_export_tests.rs"]
mod tests;
