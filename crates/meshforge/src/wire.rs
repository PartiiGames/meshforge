//! Reads the enums that carry their variant's name in a key of the object
//! (`{"op": "extrude", ...fields}`, `{"type": "bevel", ...}`).
//!
//! `#[serde(tag = "op")]` first copies the whole object into serde's private
//! buffer and then reads the fields from that: about 2 MB of code for
//! [`crate::command::Command`] alone, and a second copy of a large mesh in
//! memory. [`tagged_enum!`] keeps that derive for writing and reads through
//! [`Node`], a borrowed view of the JSON, with one reader for all enums.
//!
//! What is accepted, what is refused and every error text are those of the
//! derive (serde 1.0.229, `serde::private::de::content`): the derive itself is
//! kept in test builds and compared (`wire/tests.rs`).

#[cfg(any(feature = "command", feature = "texgen"))]
mod read;
#[cfg(any(feature = "command", feature = "texgen"))]
pub(crate) use read::*;
#[cfg(all(test, feature = "command", feature = "texgen"))]
mod tests;

/// Declares `pub enum $name` as written (it derives `Serialize` with
/// `#[serde(tag = $tag, rename_all = "snake_case", deny_unknown_fields)]`
/// itself) and adds its `Deserialize`. `$remote` is the enum's name as text;
/// `$gate` is the `cfg` under which its fields can be read.
#[allow(unused_macros)]
macro_rules! tagged_enum {
    (
        tag = $tag:literal, remote = $remote:literal, $gate:meta;
        $(#[$meta:meta])*
        pub enum $name:ident { $($body:tt)* }
    ) => {
        $(#[$meta])*
        pub enum $name { $($body)* }

        #[$gate]
        const _: () = {
            // The fields' readers and defaults, read as `{"variant": {fields}}`,
            // which is what [`crate::wire::Tagged`] offers.
            #[derive(serde::Deserialize)]
            #[serde(remote = $remote, rename_all = "snake_case", deny_unknown_fields)]
            #[allow(dead_code, clippy::large_enum_variant)]
            enum Wire { $($body)* }

            impl crate::wire::TaggedEnum for $name {
                const TAG: &'static str = $tag;
                const EXPECTING: &'static str = concat!("internally tagged enum ", $remote);
                #[inline(never)]
                fn read(t: crate::wire::Tagged<'_>) -> Result<Self, serde_json::Error> {
                    Wire::deserialize(t)
                }
            }

            impl<'de> serde::Deserialize<'de> for $name {
                fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                    crate::wire::deserialize(d)
                }
            }

            /// The derive this replaces, to compare with.
            #[cfg(test)]
            #[derive(serde::Deserialize)]
            #[serde(remote = $remote, tag = $tag, rename_all = "snake_case", deny_unknown_fields)]
            #[allow(dead_code, clippy::large_enum_variant)]
            enum Derived { $($body)* }

            #[cfg(test)]
            impl crate::wire::DerivedReader for $name {
                fn derived<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                    Derived::deserialize(d)
                }
            }
        };
    };
}
#[allow(unused_imports)]
pub(crate) use tagged_enum;
