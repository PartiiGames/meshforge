//! Reads the enums that carry their variant's name in a key of the object
//! (`{"op": "extrude", ...fields}`, `{"type": "bevel", ...}`) from JSON in
//! memory.
//!
//! `#[serde(tag = "op")]` first copies the whole object into serde's private
//! buffer and then reads the fields from that: about 2 MB of code for
//! [`crate::command::Command`] alone, and a second copy of a large mesh in
//! memory. [`from_json`] reads through [`Node`], a borrowed view of the JSON,
//! with one reader for all enums. The derived `Deserialize` stays for callers
//! that have something else than a `serde_json::Value`; a program that never
//! calls it does not contain it.
//!
//! What is accepted, what is refused and every error text are those of the
//! derive (serde 1.0.229, `serde::private::de::content`): `wire/tests.rs`
//! compares the two. That holds for serde_json as meshforge builds it; with
//! `arbitrary_precision`, turned on by another crate, numbers differ (see
//! [`crate::command::Command::from_json`]).

#[cfg(feature = "command")]
mod read;
#[cfg(feature = "command")]
pub(crate) use read::*;
#[cfg(all(test, feature = "command"))]
mod tests;

/// Declares `pub enum $name` as written, with its derives, and makes it a
/// `TaggedEnum`. `$tag` repeats its `#[serde(tag)]`, `$remote` is its name as
/// text; `$gate` is the `cfg` under which it derives `Deserialize`.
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
        };
    };
}
#[allow(unused_imports)]
pub(crate) use tagged_enum;
