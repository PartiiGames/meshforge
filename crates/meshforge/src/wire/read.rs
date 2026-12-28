// Reading without a copy is the command API's.
#![cfg_attr(not(feature = "command"), allow(dead_code))]
use serde::de::value::{MapDeserializer, SeqDeserializer};
use serde::de::{
    DeserializeSeed, Deserializer, EnumAccess, Error as _, Expected, IntoDeserializer, MapAccess,
    SeqAccess, Unexpected, VariantAccess, Visitor,
};
use serde::forward_to_deserialize_any;
use serde_json::{Error, Map, Value};
use std::borrow::Cow;
use std::cell::Cell;
use std::marker::PhantomData;

/// An enum made by `tagged_enum!`.
pub(crate) trait TaggedEnum: Sized {
    /// The key that holds the variant's name.
    const TAG: &'static str;
    /// What an error says it expected instead of a number, a text, ...
    const EXPECTING: &'static str;
    /// Reads the variant named by the tag.
    fn read(t: Tagged<'_>) -> Result<Self, Error>;
}

/// The derive a [`TaggedEnum`] replaces.
#[cfg(test)]
pub(crate) trait DerivedReader: Sized {
    fn derived<'de, D: Deserializer<'de>>(d: D) -> Result<Self, D::Error>;
}

/// Reads `T` from JSON in memory, without copying it.
pub(crate) fn from_json<T: TaggedEnum>(v: &Value) -> Result<T, Error> {
    let (tag, rest) = match v {
        Value::Object(m) => {
            let fields = Fields::Json(m, T::TAG);
            (m.get(T::TAG), Node::Map(fields))
        }
        // serde reads a list as the tag and then the fields in order.
        Value::Array(a) => (a.first(), Node::Seq(Items::Json(a.get(1..).unwrap_or(&[])))),
        v => return Err(Node::from(v).invalid_type(&T::EXPECTING)),
    };
    match tag {
        None => Err(Error::missing_field(T::TAG)),
        // JSON names a variant by text only; the index that a buffered
        // reader takes as well ([`Tag`]'s `visit_u64`) stops here.
        Some(Value::String(s)) => T::read(Tagged {
            tag: Node::Str(s),
            rest,
            known: None,
        }),
        Some(v) => Err(Node::from(v).invalid_type(&"variant identifier")),
    }
}

/// `T`'s `Deserialize`: any deserializer's value is copied first ([`Copied`]
/// keeps repeated keys, which are an error, unlike `serde_json::Value`).
pub(crate) fn deserialize<'de, T: TaggedEnum, D: Deserializer<'de>>(d: D) -> Result<T, D::Error> {
    let (tag, rest) = d.deserialize_any(TaggedVisitor::<T>(PhantomData))?;
    T::read(Tagged {
        tag: tag.node(),
        rest: rest.node(),
        known: None,
    })
    .map_err(D::Error::custom)
}

/// The variant's name, and the object without it (or the list after it).
pub(crate) struct Tagged<'a> {
    tag: Node<'a>,
    rest: Node<'a>,
    /// Set once the name turned out to be a variant's ([`Tag::check`]).
    known: Option<&'a Cell<bool>>,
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
        if let Some(k) = self.known {
            // Only the name was asked about: stop before the fields.
            k.set(true);
            return Err(Error::custom(""));
        }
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
            Node::Seq(items) => SeqDeserializer::new(items.iter()).end(),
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
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        self.0.deserialize_any(visitor)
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
    Seq(Items<'a>),
    Map(Fields<'a>),
}

/// The elements of a list.
#[derive(Clone, Copy)]
pub(crate) enum Items<'a> {
    Json(&'a [Value]),
    Copied(&'a [Copied<'a>]),
}

/// The keys and values of an object, without the tag's key.
#[derive(Clone, Copy)]
pub(crate) enum Fields<'a> {
    Json(&'a Map<String, Value>, &'static str),
    All(&'a Map<String, Value>),
    Copied(&'a [(Copied<'a>, Copied<'a>)]),
}

impl<'a> From<&'a Value> for Node<'a> {
    fn from(v: &'a Value) -> Self {
        match v {
            Value::Null => Node::Null,
            Value::Bool(b) => Node::Bool(*b),
            Value::Number(n) => match (n.as_u64(), n.as_i64()) {
                (Some(u), _) => Node::U64(u),
                (None, Some(i)) => Node::I64(i),
                (None, None) => Node::F64(n.as_f64().unwrap_or(f64::INFINITY)),
            },
            Value::String(s) => Node::Str(s),
            Value::Array(a) => Node::Seq(Items::Json(a)),
            Value::Object(m) => Node::Map(Fields::All(m)),
        }
    }
}

pub(crate) enum ItemsIter<'a> {
    Json(std::slice::Iter<'a, Value>),
    Copied(std::slice::Iter<'a, Copied<'a>>),
}

impl<'a> Items<'a> {
    fn iter(self) -> ItemsIter<'a> {
        match self {
            Items::Json(a) => ItemsIter::Json(a.iter()),
            Items::Copied(a) => ItemsIter::Copied(a.iter()),
        }
    }
}

impl<'a> Iterator for ItemsIter<'a> {
    type Item = Node<'a>;

    fn next(&mut self) -> Option<Node<'a>> {
        match self {
            ItemsIter::Json(i) => i.next().map(Node::from),
            ItemsIter::Copied(i) => i.next().map(Copied::node),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match self {
            ItemsIter::Json(i) => i.size_hint(),
            ItemsIter::Copied(i) => i.size_hint(),
        }
    }
}

pub(crate) enum FieldsIter<'a> {
    Json(serde_json::map::Iter<'a>, Option<&'static str>),
    Copied(std::slice::Iter<'a, (Copied<'a>, Copied<'a>)>),
}

impl<'a> Fields<'a> {
    fn iter(self) -> FieldsIter<'a> {
        match self {
            Fields::Json(m, tag) => FieldsIter::Json(m.iter(), Some(tag)),
            Fields::All(m) => FieldsIter::Json(m.iter(), None),
            Fields::Copied(m) => FieldsIter::Copied(m.iter()),
        }
    }
}

impl<'a> Iterator for FieldsIter<'a> {
    type Item = (Node<'a>, Node<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            FieldsIter::Json(i, tag) => loop {
                let (k, v) = i.next()?;
                if *tag == Some(k.as_str()) {
                    *tag = None;
                    continue;
                }
                return Some((Node::Str(k), Node::from(v)));
            },
            FieldsIter::Copied(i) => i.next().map(|(k, v)| (k.node(), v.node())),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match self {
            // The tag, while it is still to come, is not counted.
            FieldsIter::Json(i, tag) => {
                let n = i.len() - tag.is_some() as usize;
                (n, Some(n))
            }
            FieldsIter::Copied(i) => i.size_hint(),
        }
    }
}

impl<'a> Node<'a> {
    #[cold]
    #[inline(never)]
    fn invalid_type(self, expected: &dyn Expected) -> Error {
        Error::invalid_type(self.unexpected(), expected)
    }

    fn unexpected(self) -> Unexpected<'a> {
        match self {
            Node::Null => Unexpected::Unit,
            Node::Bool(b) => Unexpected::Bool(b),
            Node::U64(n) => Unexpected::Unsigned(n),
            Node::I64(n) => Unexpected::Signed(n),
            Node::F64(n) => Unexpected::Float(n),
            Node::Str(s) => Unexpected::Str(s),
            Node::Seq(_) => Unexpected::Seq,
            Node::Map(_) => Unexpected::Map,
        }
    }
}

impl<'de> IntoDeserializer<'de, Error> for Node<'de> {
    type Deserializer = Self;

    fn into_deserializer(self) -> Self {
        self
    }
}

fn visit_seq<'de, V: Visitor<'de>>(items: Items<'de>, visitor: V) -> Result<V::Value, Error> {
    let mut seq = SeqDeserializer::new(items.iter());
    let value = visitor.visit_seq(&mut seq)?;
    seq.end()?;
    Ok(value)
}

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
            Node::Seq(s) if s.iter().next().is_none() => visitor.visit_unit(),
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
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        match self {
            Node::Seq(items) => visit_seq(items, visitor),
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
        let got = self.0.map_or(Unexpected::UnitVariant, Node::unexpected);
        Error::invalid_type(got, &expected)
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
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        match self.0 {
            Some(Node::Map(fields)) => visit_map(fields, visitor),
            Some(Node::Seq(items)) => visit_seq(items, visitor),
            _ => Err(self.wrong("struct variant")),
        }
    }
}

/// A value copied out of any deserializer; text it lends out stays borrowed.
pub(crate) enum Copied<'de> {
    Null,
    Bool(bool),
    U64(u64),
    I64(i64),
    F64(f64),
    Str(Cow<'de, str>),
    Seq(Vec<Copied<'de>>),
    Map(Vec<(Copied<'de>, Copied<'de>)>),
}

impl Copied<'_> {
    fn node(&self) -> Node<'_> {
        match self {
            Copied::Null => Node::Null,
            Copied::Bool(b) => Node::Bool(*b),
            Copied::U64(n) => Node::U64(*n),
            Copied::I64(n) => Node::I64(*n),
            Copied::F64(n) => Node::F64(*n),
            Copied::Str(s) => Node::Str(s),
            Copied::Seq(a) => Node::Seq(Items::Copied(a)),
            Copied::Map(m) => Node::Map(Fields::Copied(m)),
        }
    }
}

impl<'de> serde::Deserialize<'de> for Copied<'de> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(CopyVisitor)
    }
}

struct CopyVisitor;

/// Room for the elements a list or an object says it has, within reason.
fn room<T>(hint: Option<usize>) -> Vec<T> {
    Vec::with_capacity(hint.unwrap_or(0).min((1 << 20) / std::mem::size_of::<T>()))
}

impl<'de> Visitor<'de> for CopyVisitor {
    type Value = Copied<'de>;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("any value")
    }

    fn visit_bool<E>(self, v: bool) -> Result<Copied<'de>, E> {
        Ok(Copied::Bool(v))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Copied<'de>, E> {
        Ok(Copied::I64(v))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Copied<'de>, E> {
        Ok(Copied::U64(v))
    }

    fn visit_f64<E>(self, v: f64) -> Result<Copied<'de>, E> {
        Ok(Copied::F64(v))
    }

    fn visit_str<E>(self, v: &str) -> Result<Copied<'de>, E> {
        Ok(Copied::Str(Cow::Owned(v.into())))
    }

    fn visit_borrowed_str<E>(self, v: &'de str) -> Result<Copied<'de>, E> {
        Ok(Copied::Str(Cow::Borrowed(v)))
    }

    fn visit_string<E>(self, v: String) -> Result<Copied<'de>, E> {
        Ok(Copied::Str(Cow::Owned(v)))
    }

    fn visit_unit<E>(self) -> Result<Copied<'de>, E> {
        Ok(Copied::Null)
    }

    fn visit_none<E>(self) -> Result<Copied<'de>, E> {
        Ok(Copied::Null)
    }

    fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Copied<'de>, D::Error> {
        d.deserialize_any(self)
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(self, d: D) -> Result<Copied<'de>, D::Error> {
        d.deserialize_any(self)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Copied<'de>, A::Error> {
        let mut out = room(seq.size_hint());
        while let Some(v) = seq.next_element()? {
            out.push(v);
        }
        Ok(Copied::Seq(out))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Copied<'de>, A::Error> {
        let mut out = room(map.size_hint());
        while let Some(e) = map.next_entry()? {
            out.push(e);
        }
        Ok(Copied::Map(out))
    }
}

/// Copies an object or a list with its tag taken out.
struct TaggedVisitor<T>(PhantomData<T>);

impl<'de, T: TaggedEnum> Visitor<'de> for TaggedVisitor<T> {
    type Value = (Copied<'de>, Copied<'de>);

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(T::EXPECTING)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        match seq.next_element_seed(Tag::<T>(PhantomData))? {
            Some(tag) => Ok((tag, CopyVisitor.visit_seq(seq)?)),
            None => Err(A::Error::missing_field(T::TAG)),
        }
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut tag = None;
        let mut fields = room(map.size_hint());
        while let Some(k) = map.next_key::<Copied>()? {
            if !matches!(&k, Copied::Str(s) if s == T::TAG) {
                fields.push((k, map.next_value()?));
            } else if tag.is_some() {
                return Err(A::Error::duplicate_field(T::TAG));
            } else {
                tag = Some(map.next_value_seed(Tag::<T>(PhantomData))?);
            }
        }
        match tag {
            Some(tag) => Ok((tag, Copied::Map(fields))),
            None => Err(A::Error::missing_field(T::TAG)),
        }
    }
}

/// The variant's name (or index, if the format gives one), refused where it
/// is read when no variant has it, so that a text's error keeps its place.
struct Tag<T>(PhantomData<T>);

impl<T: TaggedEnum> Tag<T> {
    fn check(tag: Copied<'_>) -> Result<Copied<'_>, Error> {
        let known = Cell::new(false);
        let read = T::read(Tagged {
            tag: tag.node(),
            rest: Node::Map(Fields::Copied(&[])),
            known: Some(&known),
        });
        match read {
            Err(e) if !known.get() => Err(e),
            _ => Ok(tag),
        }
    }
}

impl<'de, T: TaggedEnum> DeserializeSeed<'de> for Tag<T> {
    type Value = Copied<'de>;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Copied<'de>, D::Error> {
        d.deserialize_identifier(self)
    }
}

impl<'de, T: TaggedEnum> Visitor<'de> for Tag<T> {
    type Value = Copied<'de>;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("variant identifier")
    }

    fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Copied<'de>, E> {
        Self::check(Copied::U64(v)).map_err(E::custom)
    }

    fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Copied<'de>, E> {
        Self::check(Copied::Str(Cow::Owned(v.into()))).map_err(E::custom)
    }

    fn visit_borrowed_str<E: serde::de::Error>(self, v: &'de str) -> Result<Copied<'de>, E> {
        Self::check(Copied::Str(Cow::Borrowed(v))).map_err(E::custom)
    }
}
