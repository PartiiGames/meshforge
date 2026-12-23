//! Face tags written by the shape builders ([`revolve`](super::revolve),
//! [`loft`](super::loft)).
//!
//! They use the command API's built-in tag layer (`command::tags`): one
//! `I32` face layer named [`TAG_LAYER`] whose bits are the built-in tags, in
//! the order of `command::tags::BUILTIN` (a test there checks the bits
//! below match). Face layers travel with their faces through every edit, so
//! `{"tag":"inner"}` or `{"tag":"cap_top"}` keep working after edits.

use crate::attr::{AttrData, AttrDomain};
use crate::mesh::Mesh;

/// The built-in tag layer (same name as `command::tags::TAG_LAYER`).
pub const TAG_LAYER: &str = "tags";

/// Bits of the built-in tags the builders use (`command::tags::BUILTIN`).
pub const TAG_BITS: &[(&str, u32)] = &[
    ("top", 1 << 0),
    ("bottom", 1 << 1),
    ("side", 1 << 2),
    ("cap", 1 << 3),
    ("inner", 1 << 14),
    ("cap_start", 1 << 15),
    ("cap_end", 1 << 16),
];

fn bit(name: &str) -> u32 {
    TAG_BITS
        .iter()
        .find(|(n, _)| *n == name)
        .map_or(0, |(_, b)| *b)
}

/// The bits a builder face tag sets: `cap_top` = top + cap, `cap_bottom` =
/// bottom + cap, `cap_start` / `cap_end` also set cap, `side` and `inner`
/// their own bit.
pub fn shape_tag_bits(tag: &str) -> u32 {
    match tag {
        "cap_top" => bit("top") | bit("cap"),
        "cap_bottom" => bit("bottom") | bit("cap"),
        "cap_start" | "cap_end" => bit(tag) | bit("cap"),
        t => bit(t),
    }
}

/// One run of faces with the same tag: ids `first..=last`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagRange {
    /// Tag name.
    pub tag: &'static str,
    /// First face id.
    pub first: u32,
    /// Last face id (inclusive).
    pub last: u32,
}

/// Writes `tags` (one per face, in face-id order of a freshly built mesh)
/// into the [`TAG_LAYER`] bits and returns the contiguous runs.
pub fn write_face_tags(m: &mut Mesh, tags: &[&'static str]) -> Vec<TagRange> {
    let mut l = vec![0i32; m.face_slots()];
    // Tags come in long runs: look each run's bits up once.
    let mut last: Option<(&str, i32)> = None;
    for (i, t) in tags.iter().enumerate() {
        let b = match last {
            Some((lt, b)) if lt == *t => b,
            _ => shape_tag_bits(t) as i32,
        };
        last = Some((t, b));
        l[i] = b;
    }
    m.discard_attr(AttrDomain::Face, TAG_LAYER);
    let _ = m.set_attr(AttrDomain::Face, TAG_LAYER, AttrData::I32(l));
    let mut out: Vec<TagRange> = Vec::new();
    for (i, t) in tags.iter().enumerate() {
        match out.last_mut() {
            Some(r) if r.tag == *t && r.last + 1 == i as u32 => r.last = i as u32,
            _ => out.push(TagRange {
                tag: t,
                first: i as u32,
                last: i as u32,
            }),
        }
    }
    out
}
