use serde::de::value::SeqDeserializer;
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

/// The entries of an object, or the elements of a list under the names of a
/// struct's fields. Both are the same type, so that a struct has one reader.
struct Entries<'a> {
    rest: FieldsIter<'a>,
    value: Option<Node<'a>>,
    taken: usize,
    /// The reader asked for an entry after the last one.
    finished: bool,
}

impl<'a> Entries<'a> {
    fn new(fields: Fields<'a>) -> Self {
        Entries {
            rest: fields.iter(),
            value: None,
            taken: 0,
            finished: false,
        }
    }

    /// An error if the reader left entries (serde's `MapDeserializer::end`).
    fn end(self) -> Result<(), Error> {
        match self.rest.count() {
            0 => Ok(()),
            left => Err(too_many(self.taken + left, self.taken, "map")),
        }
    }
}

impl<'de> MapAccess<'de> for Entries<'de> {
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Error> {
        match self.rest.next() {
            Some((k, v)) => {
                self.value = Some(v);
                self.taken += 1;
                seed.deserialize(k).map(Some)
            }
            None => {
                self.finished = true;
                Ok(None)
            }
        }
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Error> {
        seed.deserialize(self.value.take().expect("a key was read first"))
    }

    fn size_hint(&self) -> Option<usize> {
        self.rest.size_hint().1
    }
}

/// Not inlined: linked with fat LTO, a command's reader would otherwise hold
/// those of all its fields' structs, and all commands' readers would be one
/// function of half a megabyte, slow to start in a browser.
#[inline(never)]
fn read_entries<'de, V: Visitor<'de>>(
    entries: &mut Entries<'de>,
    visitor: V,
) -> Result<V::Value, Error> {
    visitor.visit_map(entries)
}

fn visit_map<'de, V: Visitor<'de>>(fields: Fields<'de>, visitor: V) -> Result<V::Value, Error> {
    let mut entries = Entries::new(fields);
    let value = read_entries(&mut entries, visitor)?;
    entries.end()?;
    Ok(value)
}

/// Reads a struct with the fields `names` from a list of their values, as the
/// derive's `visit_seq` does, but through `visit_map`: a second reader for
/// every struct is 0.1 MB in the browser build. The errors are those of
/// `visit_seq`.
///
/// It needs every field that may be missing from an object to be one that may
/// be missing from a list: an `Option` without `#[serde(default)]` is not
/// (`lists_of_every_length_read_alike` finds one).
fn visit_listed<'de, V: Visitor<'de>>(
    items: &'de [Value],
    names: &'static [&'static str],
    visitor: V,
) -> Result<V::Value, Error> {
    let short = items.len() < names.len();
    let expected = if short {
        expecting(&visitor)
    } else {
        String::new()
    };
    let mut entries = Entries::new(Fields::Listed(items, names));
    match read_entries(&mut entries, visitor) {
        Ok(_) if items.len() > names.len() => Err(too_many(items.len(), names.len(), "sequence")),
        // The elements were read without an error; a field after them is missing.
        Err(e) if short && entries.finished => Err(too_few(e, items.len(), names, &expected)),
        r => r,
    }
}

#[inline(never)]
fn expecting(v: &dyn Expected) -> String {
    v.to_string()
}

fn elements(n: usize) -> String {
    format!("{n} element{}", if n == 1 { "" } else { "s" })
}

#[cold]
#[inline(never)]
fn too_many(len: usize, taken: usize, of: &str) -> Error {
    Error::invalid_length(len, &format!("{} in {of}", elements(taken)).as_str())
}

/// The derive's error for a list that ends before the field `e` misses.
#[cold]
#[inline(never)]
fn too_few(e: Error, len: usize, names: &[&str], expected: &str) -> Error {
    let text = e.to_string();
    let name = text
        .strip_prefix("missing field `")
        .and_then(|t| t.strip_suffix('`'));
    match name.and_then(|n| names[len..].iter().position(|m| *m == n)) {
        Some(i) => Error::invalid_length(
            len + i,
            &format!("{expected} with {}", elements(names.len())).as_str(),
        ),
        None => e,
    }
}

fn visit_seq<'de, V: Visitor<'de>>(items: &'de [Value], visitor: V) -> Result<V::Value, Error> {
    let mut seq = SeqDeserializer::new(items.iter().map(Node::from));
    let value = visitor.visit_seq(&mut seq)?;
    seq.end()?;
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
