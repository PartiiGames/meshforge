//! Size experiment (not for merging as is): enums tagged by one key on the
//! wire (`{"op": "extrude", ...fields}`), read from one deserializer,
//! `serde_json::Value`, as `{"extrude": {...fields}}`. Serde's own internally
//! tagged form instantiates every variant and field once more for its
//! buffered `Content`.
use serde_json::{Map, Value};

pub(crate) fn outer(v: Value, tag: &'static str) -> Result<Value, serde_json::Error> {
    use serde::de::Error;
    let Value::Object(mut m) = v else {
        return Err(Error::custom(format!("invalid type: expected an object with a `{tag}`")));
    };
    let name = match m.remove(tag) {
        Some(Value::String(s)) => s,
        Some(_) => return Err(Error::custom(format!("invalid type: `{tag}` is a string"))),
        None => return Err(Error::custom(format!("missing field `{tag}`"))),
    };
    let mut o = Map::new();
    o.insert(name, Value::Object(m));
    Ok(Value::Object(o))
}

pub(crate) fn flat(v: Value, tag: &'static str) -> Value {
    let mut out = Map::new();
    if let Value::Object(m) = v {
        for (name, fields) in m {
            out.insert(tag.into(), Value::String(name));
            if let Value::Object(f) = fields {
                out.extend(f);
            }
        }
    }
    Value::Object(out)
}

/// The trait impls of a `#[serde(remote = "Self")]` enum with tag `$tag`.
macro_rules! tagged {
    ($t:ty, $tag:literal) => {
        impl<'de> serde::Deserialize<'de> for $t {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let v = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
                $crate::wire::outer(v, $tag)
                    .and_then(|v| <$t>::deserialize(v))
                    .map_err(serde::de::Error::custom)
            }
        }
        impl serde::Serialize for $t {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                let v = <$t>::serialize(self, serde_json::value::Serializer)
                    .map_err(serde::ser::Error::custom)?;
                serde::Serialize::serialize(&$crate::wire::flat(v, $tag), s)
            }
        }
    };
}
pub(crate) use tagged;
