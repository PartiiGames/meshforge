use serde::de::value::{MapDeserializer, SeqDeserializer};
use serde::de::{
    DeserializeSeed, Deserializer, EnumAccess, Error as _, Expected, IntoDeserializer, MapAccess,
    Unexpected, VariantAccess, Visitor,
};
use serde::forward_to_deserialize_any;
use serde_json::{Error, Map, Value};
use std::sync::LazyLock;

/// An enum made by `tagged_enum!`.
pub(crate) trait TaggedEnum: Sized {
    /// The key that holds the variant's name.
    const TAG: &'static str;
    /// What an error says it expected instead of a number, a text, ...
    const EXPECTING: &'static str;
    /// Reads the variant named by the tag.
    fn read(t: Tagged<'_>) -> Result<Self, Error>;
}

/// Reads `T` from JSON in memory, without copying it.
pub(crate) fn from_json<T: TaggedEnum>(v: &Value) -> Result<T, Error> {
    let (tag, rest) = match v {
        Value::Object(m) => {
            let fields = Fields::Tagged(m, T::TAG);
            (m.get(T::TAG), Node::Map(fields))
        }
        // serde reads a list as the tag and then the fields in order.
        Value::Array(a) => (a.first(), Node::Seq(a.get(1..).unwrap_or(&[]))),
        v => return Err(Node::from(v).invalid_type(&T::EXPECTING)),
    };
    match tag {
        None => Err(Error::missing_field(T::TAG)),
        // By text only, unlike the enums inside a command, which the derive
        // reads from its buffer (`deserialize_identifier`).
        Some(Value::String(s)) => T::read(Tagged {
            tag: Node::Str(s),
            rest,
        }),
        Some(v) => Err(Node::from(v).invalid_type(&"variant identifier")),
    }
}

/// The variant's name, and the object without it (or the list after it).
pub(crate) struct Tagged<'a> {
    tag: Node<'a>,
    rest: Node<'a>,
}

impl<'de> Deserializer<'de> for Tagged<'de> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_enum(self)
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf option unit unit_struct newtype_struct seq tuple
        tuple_struct map struct enum identifier ignored_any
    }
}

impl<'de> EnumAccess<'de> for Tagged<'de> {
    type Error = Error;
    type Variant = TaggedFields<'de>;

    fn variant_seed<S: DeserializeSeed<'de>>(
        self,
        seed: S,
    ) -> Result<(S::Value, Self::Variant), Error> {
        let variant = seed.deserialize(self.tag)?;
        Ok((variant, TaggedFields(self.rest)))
    }
}

/// The fields of a [`Tagged`] variant.
pub(crate) struct TaggedFields<'a>(Node<'a>);

impl<'de> VariantAccess<'de> for TaggedFields<'de> {
    type Error = Error;

    /// Other keys next to a unit variant's tag are ignored, list elements
    /// are not.
    fn unit_variant(self) -> Result<(), Error> {
        match self.0 {
            Node::Seq(items) => SeqDeserializer::new(items.iter().map(Node::from)).end(),
            _ => Ok(()),
        }
    }

    fn newtype_variant_seed<S: DeserializeSeed<'de>>(self, seed: S) -> Result<S::Value, Error> {
        seed.deserialize(self.0)
    }

    fn tuple_variant<V: Visitor<'de>>(self, _: usize, visitor: V) -> Result<V::Value, Error> {
        self.0.deserialize_any(visitor)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        names: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        self.0.deserialize_struct("", names, visitor)
    }
}

/// One JSON value, borrowed. Reads like serde's buffered `Content`
/// (`ContentDeserializer`), error texts included.
#[derive(Clone, Copy)]
pub(crate) enum Node<'a> {
    Null,
    Bool(bool),
    U64(u64),
    I64(i64),
    F64(f64),
    Str(&'a str),
    Seq(&'a [Value]),
    Map(Fields<'a>),
}

/// The keys and values of an object.
#[derive(Clone, Copy)]
pub(crate) enum Fields<'a> {
    /// Without this key, the tag's.
    Tagged(&'a Map<String, Value>, &'static str),
    All(&'a Map<String, Value>),
    /// A list whose elements are the fields of these names, in order.
    Listed(&'a [Value], &'static [&'static str]),
}

/// What a number no `f64` holds (`1e400`) reads as: an object, as serde_json
/// itself hands one over, so that no field takes it.
static OUT_OF_RANGE: LazyLock<Map<String, Value>> = LazyLock::new(|| {
    let mut m = Map::new();
    m.insert("$serde_json::private::Number".into(), "out of range".into());
    m
});

impl<'a> From<&'a Value> for Node<'a> {
    fn from(v: &'a Value) -> Self {
        match v {
            Value::Null => Node::Null,
            Value::Bool(b) => Node::Bool(*b),
            Value::Number(n) => match (n.as_u64(), n.as_i64()) {
                (Some(u), _) => Node::U64(u),
                (None, Some(i)) => Node::I64(i),
                (None, None) => match n.as_f64() {
                    Some(f) => Node::F64(f),
                    // Only with serde_json's "arbitrary_precision", which
                    // another crate of the program may turn on.
                    None => Node::Map(Fields::All(&OUT_OF_RANGE)),
                },
            },
            Value::String(s) => Node::Str(s),
            Value::Array(a) => Node::Seq(a),
            Value::Object(m) => Node::Map(Fields::All(m)),
        }
    }
}

pub(crate) enum FieldsIter<'a> {
    Object {
        fields: serde_json::map::Iter<'a>,
        /// The tag, while it is still to come.
        tag: Option<&'static str>,
    },
    Listed(&'a [Value], &'static [&'static str]),
}

impl<'a> Fields<'a> {
    fn iter(self) -> FieldsIter<'a> {
        let (m, tag) = match self {
            Fields::Tagged(m, tag) => (m, Some(tag)),
            Fields::All(m) => (m, None),
            Fields::Listed(items, names) => return FieldsIter::Listed(items, names),
        };
        FieldsIter::Object {
            fields: m.iter(),
            tag,
        }
    }
}

impl<'a> Iterator for FieldsIter<'a> {
    type Item = (Node<'a>, Node<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            FieldsIter::Object { fields, tag } => loop {
                let (k, v) = fields.next()?;
                if *tag == Some(k.as_str()) {
                    *tag = None;
                    continue;
                }
                return Some((Node::Str(k), Node::from(v)));
            },
            FieldsIter::Listed(items, names) => {
                let ((v, rest), (k, more)) = (items.split_first()?, names.split_first()?);
                (*items, *names) = (rest, more);
                Some((Node::Str(k), Node::from(v)))
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = match self {
            FieldsIter::Object { fields, tag } => fields.len() - tag.is_some() as usize,
            FieldsIter::Listed(items, names) => items.len().min(names.len()),
        };
        (n, Some(n))
    }
}

impl<'a> Node<'a> {
    #[cold]
    #[inline(never)]
    fn invalid_type(self, expected: &dyn Expected) -> Error {
        let got = match self {
            Node::Null => Unexpected::Unit,
            Node::Bool(b) => Unexpected::Bool(b),
            Node::U64(n) => Unexpected::Unsigned(n),
            Node::I64(n) => Unexpected::Signed(n),
            Node::F64(n) => Unexpected::Float(n),
            Node::Str(s) => Unexpected::Str(s),
            Node::Seq(_) => Unexpected::Seq,
            Node::Map(_) => Unexpected::Map,
        };
        Error::invalid_type(got, expected)
    }
}

impl<'de> IntoDeserializer<'de, Error> for Node<'de> {
    type Deserializer = Self;

    fn into_deserializer(self) -> Self {
        self
    }
}

fn visit_seq<'de, V: Visitor<'de>>(items: &'de [Value], visitor: V) -> Result<V::Value, Error> {
    let mut seq = SeqDeserializer::new(items.iter().map(Node::from));
    let value = visitor.visit_seq(&mut seq)?;
    seq.end()?;
    Ok(value)
}

/// Reads a struct with these fields from a list. It goes through `visit_map`,
/// so that no struct needs a second reader for lists (0.2 MB in the browser
/// build); the errors are those of a list.
fn visit_listed<'de, V: Visitor<'de>>(
    items: &'de [Value],
    names: &'static [&'static str],
    visitor: V,
) -> Result<V::Value, Error> {
    let mut expected = String::new();
    if items.len() < names.len() {
        expected = expecting(&visitor);
    }
    let mut map = MapDeserializer::new(Fields::Listed(items, names).iter());
    match visitor.visit_map(&mut map) {
        Ok(v) if items.len() <= names.len() => Ok(v),
        Ok(_) => Err(too_many(items.len(), names.len())),
        // Every element was read: a field after them is missing.
        Err(e)
            if items.len() < names.len() && map.next_key::<serde::de::IgnoredAny>()?.is_none() =>
        {
            Err(too_few(e, items.len(), names, &expected))
        }
        Err(e) => Err(e),
    }
}

#[inline(never)]
fn expecting(v: &dyn Expected) -> String {
    v.to_string()
}

#[cold]
#[inline(never)]
fn too_many(got: usize, taken: usize) -> Error {
    let s = if taken == 1 { "" } else { "s" };
    Error::invalid_length(got, &format!("{taken} element{s} in sequence").as_str())
}

#[cold]
#[inline(never)]
fn too_few(e: Error, got: usize, names: &[&str], expected: &str) -> Error {
    let text = e.to_string();
    let missing = text
        .strip_prefix("missing field `")
        .and_then(|t| t.strip_suffix('`'));
    match missing.and_then(|m| names.iter().skip(got).position(|n| *n == m)) {
        Some(i) => Error::invalid_length(
            got + i,
            &format!("{expected} with {} elements", names.len()).as_str(),
        ),
        None => e,
    }
}

#[inline(never)]
fn visit_map<'de, V: Visitor<'de>>(fields: Fields<'de>, visitor: V) -> Result<V::Value, Error> {
    let mut map = MapDeserializer::new(fields.iter());
    let value = visitor.visit_map(&mut map)?;
    map.end()?;
    Ok(value)
}

macro_rules! numbers {
    ($($int:ident)*, $($float:ident)*) => {
        $(fn $int<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
            match self {
                Node::U64(n) => visitor.visit_u64(n),
                Node::I64(n) => visitor.visit_i64(n),
                v => Err(v.invalid_type(&visitor)),
            }
        })*
        $(fn $float<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
            match self {
                Node::F64(n) => visitor.visit_f64(n),
                Node::U64(n) => visitor.visit_u64(n),
                Node::I64(n) => visitor.visit_i64(n),
                v => Err(v.invalid_type(&visitor)),
            }
        })*
    };
}

impl<'de> Deserializer<'de> for Node<'de> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self {
            Node::Null => visitor.visit_unit(),
            Node::Bool(b) => visitor.visit_bool(b),
            Node::U64(n) => visitor.visit_u64(n),
            Node::I64(n) => visitor.visit_i64(n),
            Node::F64(n) => visitor.visit_f64(n),
            Node::Str(s) => visitor.visit_borrowed_str(s),
            Node::Seq(items) => visit_seq(items, visitor),
            Node::Map(fields) => visit_map(fields, visitor),
        }
    }

    numbers! {
        deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64
        deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64,
        deserialize_f32 deserialize_f64
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self {
            Node::Bool(b) => visitor.visit_bool(b),
            v => Err(v.invalid_type(&visitor)),
        }
    }

    fn deserialize_char<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_str(visitor)
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self {
            Node::Str(s) => visitor.visit_borrowed_str(s),
            v => Err(v.invalid_type(&visitor)),
        }
    }

    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_str(visitor)
    }

    fn deserialize_bytes<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self {
            Node::Str(s) => visitor.visit_borrowed_str(s),
            Node::Seq(items) => visit_seq(items, visitor),
            v => Err(v.invalid_type(&visitor)),
        }
    }

    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_bytes(visitor)
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self {
            Node::Null => visitor.visit_unit(),
            v => visitor.visit_some(v),
        }
    }

    /// `{}` too, as in serde's buffered reader: `{"cube": {}}` names the
    /// variant `cube` like `"cube"` does.
    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self {
            Node::Null => visitor.visit_unit(),
            Node::Map(m) if m.iter().next().is_none() => visitor.visit_unit(),
            v => Err(v.invalid_type(&visitor)),
        }
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        visitor: V,
    ) -> Result<V::Value, Error> {
        match self {
            Node::Map(m) if m.iter().next().is_none() => visitor.visit_unit(),
            Node::Seq([]) => visitor.visit_unit(),
            v => v.deserialize_any(visitor),
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        visitor: V,
    ) -> Result<V::Value, Error> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self {
            Node::Seq(items) => visit_seq(items, visitor),
            v => Err(v.invalid_type(&visitor)),
        }
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, _: usize, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: usize,
        visitor: V,
    ) -> Result<V::Value, Error> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self {
            Node::Map(fields) => visit_map(fields, visitor),
            v => Err(v.invalid_type(&visitor)),
        }
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        names: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        match self {
            Node::Seq(items) => visit_listed(items, names, visitor),
            Node::Map(fields) => visit_map(fields, visitor),
            v => Err(v.invalid_type(&visitor)),
        }
    }

    /// `"name"` or `{"name": value}`.
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        let (variant, value) = match self {
            Node::Map(fields) => {
                let mut fields = fields.iter();
                match (fields.next(), fields.next()) {
                    (Some((name, value)), None) => (name, Some(value)),
                    _ => {
                        return Err(Error::invalid_value(
                            Unexpected::Map,
                            &"map with a single key",
                        ))
                    }
                }
            }
            Node::Str(_) => (self, None),
            v => return Err(v.invalid_type(&"string or map")),
        };
        visitor.visit_enum(PlainEnum { variant, value })
    }

    /// An index too, as in serde's buffered reader.
    fn deserialize_identifier<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self {
            Node::Str(s) => visitor.visit_borrowed_str(s),
            Node::U64(n) => visitor.visit_u64(n),
            v => Err(v.invalid_type(&visitor)),
        }
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_unit()
    }
}

/// An ordinary (externally tagged) enum inside a command.
struct PlainEnum<'a> {
    variant: Node<'a>,
    value: Option<Node<'a>>,
}

impl<'de> EnumAccess<'de> for PlainEnum<'de> {
    type Error = Error;
    type Variant = PlainValue<'de>;

    fn variant_seed<S: DeserializeSeed<'de>>(
        self,
        seed: S,
    ) -> Result<(S::Value, Self::Variant), Error> {
        Ok((seed.deserialize(self.variant)?, PlainValue(self.value)))
    }
}

struct PlainValue<'a>(Option<Node<'a>>);

impl PlainValue<'_> {
    #[cold]
    fn wrong(self, expected: &'static str) -> Error {
        match self.0 {
            Some(v) => v.invalid_type(&expected),
            None => Error::invalid_type(Unexpected::UnitVariant, &expected),
        }
    }
}

impl<'de> VariantAccess<'de> for PlainValue<'de> {
    type Error = Error;

    fn unit_variant(self) -> Result<(), Error> {
        match self.0 {
            Some(v) => serde::Deserialize::deserialize(v),
            None => Ok(()),
        }
    }

    fn newtype_variant_seed<S: DeserializeSeed<'de>>(self, seed: S) -> Result<S::Value, Error> {
        match self.0 {
            Some(v) => seed.deserialize(v),
            None => Err(self.wrong("newtype variant")),
        }
    }

    fn tuple_variant<V: Visitor<'de>>(self, _: usize, visitor: V) -> Result<V::Value, Error> {
        match self.0 {
            Some(Node::Seq(items)) => visit_seq(items, visitor),
            _ => Err(self.wrong("tuple variant")),
        }
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        names: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        match self.0 {
            Some(Node::Map(fields)) => visit_map(fields, visitor),
            Some(Node::Seq(items)) => visit_listed(items, names, visitor),
            _ => Err(self.wrong("struct variant")),
        }
    }
}
