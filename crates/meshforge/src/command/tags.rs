//! Semantic face tags: names such as `top`, `side`, `extruded` or `bevel`
//! that primitives and edit commands write on faces, so an agent can select
//! `{"tag":"top"}` instead of face ids.
//!
//! Storage: the built-in tags are bits of one `I32` face layer
//! ([`TAG_LAYER`]). Face layers travel with their faces through every op
//! (split faces copy their parent's value, joined and boolean results keep
//! each source face's value, decimate keeps the value of faces that
//! survive), so tags survive edits without per-op code; only the ops that
//! *make* faces add their own tag here. Nothing tag-related is exported:
//! glTF and OBJ output, and so the file hashes, are unchanged.
//!
//! Tags never move geometry. The layer is part of
//! [`crate::modifiers::mesh_content_hash`] (the modifier stage cache key,
//! which must see every layer), which is internal and not reported.

use super::types::{BooleanMode, CommandError, PrimitiveKind};
use crate::attr::{AttrData, AttrDomain};
use crate::{FaceId, Mesh};
use std::collections::BTreeMap;

/// Face layer holding the built-in tags as bits (`I32`).
pub const TAG_LAYER: &str = "tags";

/// Prefix of the face layer of a user tag (`tag:handle`, `I32` 0 or 1).
pub const USER_TAG_PREFIX: &str = "tag:";

/// Longest user tag name.
const MAX_NAME: usize = 32;

/// Most user tags one object can carry (each is its own face layer).
pub const MAX_USER_TAGS: usize = 64;

/// Built-in tags, in bit order (bit `i` = `BUILTIN[i]`).
/// Bits 14..=16 (`inner`, `cap_start`, `cap_end`) are written by the
/// revolve / loft / sweep generators.
pub const BUILTIN: [&str; 17] = [
    "top",
    "bottom",
    "side",
    "cap",
    "front",
    "back",
    "left",
    "right",
    "extruded",
    "extrude_wall",
    "inset",
    "inset_wall",
    "bevel",
    "cut_wall",
    "inner",
    "cap_start",
    "cap_end",
];

const fn b(i: u32) -> u32 {
    1 << i
}
const TOP: u32 = b(0);
const BOTTOM: u32 = b(1);
const SIDE: u32 = b(2);
const CAP: u32 = b(3);
const FRONT: u32 = b(4);
const BACK: u32 = b(5);
const LEFT: u32 = b(6);
const RIGHT: u32 = b(7);
const EXTRUDED: u32 = b(8);
const EXTRUDE_WALL: u32 = b(9);
const INSET: u32 = b(10);
const INSET_WALL: u32 = b(11);
const BEVEL: u32 = b(12);
const CUT_WALL: u32 = b(13);
/// Every built-in tag.
const ALL_BUILTIN: u32 = (1 << BUILTIN.len()) - 1;
/// Tags written by edit ops (not by primitives).
const OP_TAGS: u32 = EXTRUDED | EXTRUDE_WALL | INSET | INSET_WALL | BEVEL | CUT_WALL;
/// Temporary mark on a boolean cutter's faces (never left on a mesh).
const CUTTER_MARK: u32 = 1 << 31;

/// Bit of a built-in tag.
fn builtin_bit(name: &str) -> Option<u32> {
    BUILTIN.iter().position(|&n| n == name).map(|i| 1 << i)
}

fn layer(m: &Mesh) -> Option<&[i32]> {
    m.attr(AttrDomain::Face, TAG_LAYER)
        .and_then(AttrData::as_i32)
}

fn layer_mut(m: &mut Mesh) -> &mut [i32] {
    if layer(m).is_none() {
        let n = m.face_slots();
        // A non-integer layer of that name (from an import) is replaced.
        m.discard_attr(AttrDomain::Face, TAG_LAYER);
        let _ = m.set_attr(AttrDomain::Face, TAG_LAYER, AttrData::I32(vec![0; n]));
    }
    m.attr_mut(AttrDomain::Face, TAG_LAYER)
        .and_then(AttrData::as_i32_mut)
        .expect("just made")
}

/// Clears `clear` and sets `set` on `faces`.
fn update(m: &mut Mesh, faces: &[u32], clear: u32, set: u32) {
    if faces.is_empty() {
        return;
    }
    let l = layer_mut(m);
    for &f in faces {
        if let Some(x) = l.get_mut(f as usize) {
            *x = ((*x as u32 & !clear) | set) as i32;
        }
    }
}

fn user_layer<'a>(m: &'a Mesh, name: &str) -> Option<&'a [i32]> {
    m.attr(AttrDomain::Face, &format!("{USER_TAG_PREFIX}{name}"))
        .and_then(AttrData::as_i32)
}

/// User tag names with a layer on `m`, in layer order.
pub(crate) fn user_names(m: &Mesh) -> Vec<String> {
    m.attr_names(AttrDomain::Face)
        .filter_map(|n| n.strip_prefix(USER_TAG_PREFIX))
        .filter(|n| user_layer(m, n).is_some())
        .map(str::to_string)
        .collect()
}

/// Per face slot: does the face carry tag `name`? `None` if `name` is not
/// a built-in tag and no face layer holds it.
pub(crate) fn mask(m: &Mesh, name: &str) -> Option<Vec<bool>> {
    let n = m.face_slots();
    if let Some(l) = user_layer(m, name) {
        return Some((0..n).map(|i| l[i] != 0).collect());
    }
    // Compound names the shape builders document: a cap facing up / down.
    let bit = match name {
        "cap_top" => TOP | CAP,
        "cap_bottom" => BOTTOM | CAP,
        _ => builtin_bit(name)?,
    };
    Some(match layer(m) {
        Some(l) => (0..n).map(|i| l[i] as u32 & bit == bit).collect(),
        None => vec![false; n],
    })
}

/// Checks a user tag name: 1..=32 of `a-z`, `0-9`, `_`, `-`, starting
/// with a letter.
pub(crate) fn check_name(name: &str) -> Result<(), CommandError> {
    let ok = !name.is_empty()
        && name.len() <= MAX_NAME
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
    if ok {
        Ok(())
    } else {
        Err(CommandError::invalid_with(
            "name",
            format!("'{name}' is not a valid tag name"),
            "1 to 32 characters of a-z, 0-9, _ and -, starting with a letter",
            "e.g. \"handle\", \"seat\" or \"left_leg\"",
        ))
    }
}

/// Sets (`on`) or clears tag `name` on `faces`; returns how many faces
/// changed. A built-in name sets its bit; any other name its own layer
/// (made on first use, dropped when no face carries it any more).
pub(crate) fn set(m: &mut Mesh, faces: &[u32], name: &str, on: bool) -> usize {
    if let Some(bit) = builtin_bit(name) {
        let before = mask(m, name).unwrap_or_default();
        let changed = faces.iter().filter(|&&f| before[f as usize] != on).count();
        if on {
            update(m, faces, 0, bit);
        } else if layer(m).is_some() {
            update(m, faces, bit, 0);
        }
        return changed;
    }
    let key = format!("{USER_TAG_PREFIX}{name}");
    if user_layer(m, name).is_none() {
        if !on {
            return 0;
        }
        m.discard_attr(AttrDomain::Face, &key);
        let n = m.face_slots();
        let _ = m.set_attr(AttrDomain::Face, &key, AttrData::I32(vec![0; n]));
    }
    let l = m
        .attr_mut(AttrDomain::Face, &key)
        .and_then(AttrData::as_i32_mut)
        .expect("made above");
    let mut changed = 0;
    for &f in faces {
        let x = &mut l[f as usize];
        if (*x != 0) != on {
            *x = on as i32;
            changed += 1;
        }
    }
    if !on {
        let l = user_layer(m, name).expect("made above");
        if !m.faces().any(|f| l[f.index()] != 0) {
            m.discard_attr(AttrDomain::Face, &key);
        }
    }
    changed
}

/// The error when tagging `name` would add a user tag past
/// [`MAX_USER_TAGS`]; `None` when it fits (or the tag exists already).
pub(crate) fn check_room(m: &Mesh, object: &str, name: &str) -> Option<CommandError> {
    if builtin_bit(name).is_some() || user_layer(m, name).is_some() {
        return None;
    }
    let n = user_names(m).len();
    (n >= MAX_USER_TAGS).then(|| {
        CommandError::invalid_with(
            "name",
            format!("'{object}' already has {n} user tags, the most an object can carry"),
            format!("at most {MAX_USER_TAGS} user tags per object"),
            "reuse a tag, or untag one you no longer need from all its faces",
        )
    })
}

/// Tags present on live faces, with how many faces carry each.
pub(crate) fn counts(m: &Mesh) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for n in user_names(m) {
        let l = user_layer(m, &n).expect("listed");
        let c = m.faces().filter(|f| l[f.index()] != 0).count();
        if c > 0 {
            out.insert(n, c);
        }
    }
    let Some(l) = layer(m) else {
        return out;
    };
    let mut c = [0usize; BUILTIN.len()];
    for f in m.faces() {
        let x = l[f.index()] as u32;
        if x == 0 {
            continue;
        }
        for (i, n) in c.iter_mut().enumerate() {
            *n += (x >> i & 1) as usize;
        }
    }
    for (i, &n) in c.iter().enumerate() {
        if n > 0 {
            out.insert(BUILTIN[i].to_string(), n);
        }
    }
    out
}

/// Tag names of one face; `users` is [`user_names`] of `m` (computed once
/// per query, not per face).
pub(crate) fn face_tags(m: &Mesh, f: FaceId, users: &[String]) -> Vec<String> {
    let x = layer(m).map_or(0, |l| l[f.index()] as u32);
    let mut out: Vec<String> = BUILTIN
        .iter()
        .enumerate()
        .filter(|(i, _)| x >> i & 1 != 0)
        .map(|(_, n)| n.to_string())
        .collect();
    for n in users {
        if user_layer(m, n).is_some_and(|l| l[f.index()] != 0) {
            out.push(n.clone());
        }
    }
    out
}

/// Names in `after` that are not in `before`.
pub(crate) fn added(
    before: &BTreeMap<String, usize>,
    after: &BTreeMap<String, usize>,
) -> Vec<String> {
    after
        .keys()
        .filter(|k| !before.contains_key(*k))
        .cloned()
        .collect()
}

/// The error for a tag name that no face carries and that is not built in.
pub(crate) fn unknown(m: &Mesh, object: &str, field: &str, name: &str) -> CommandError {
    let present: Vec<String> = counts(m).into_keys().collect();
    CommandError::invalid_with(
        field,
        format!("'{name}' is not a tag; no face of '{object}' carries it"),
        if present.is_empty() {
            format!("a built-in tag: {}", BUILTIN.join(", "))
        } else {
            format!("a tag on '{object}': {}", present.join(", "))
        },
        format!(
            "built-in tags are {}; query with \"include\":[\"tags\"] lists the tags an object has",
            BUILTIN.join(", ")
        ),
    )
}

/// Writes the positional tags of a fresh primitive (from face normals, so
/// it does not depend on face order).
/// Which generator made a mesh, for [`tag_generated`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Generated {
    /// `helix` tube: side quads, then (when capped) the start and end caps.
    HelixTube {
        /// The tube has its two caps (the last two faces).
        capped: bool,
    },
    /// `thread`: side quads, then the top and bottom caps (the last two faces).
    Thread,
}

/// Tags a generated mesh by its face order: `side` on the body; for the
/// helix tube `cap` + `cap_start` / `cap_end`, for the thread `cap` + `top` /
/// `bottom`.
pub(crate) fn tag_generated(m: &mut Mesh, g: Generated) {
    const CAP_START: u32 = 1 << 15;
    const CAP_END: u32 = 1 << 16;
    let faces: Vec<u32> = m.faces().map(|f| f.raw()).collect();
    let n = faces.len();
    let (caps, a, b) = match g {
        Generated::HelixTube { capped } => {
            (if capped { 2 } else { 0 }, CAP | CAP_START, CAP | CAP_END)
        }
        Generated::Thread => (2, TOP | CAP, BOTTOM | CAP),
    };
    let l = layer_mut(m);
    for (i, f) in faces.into_iter().enumerate() {
        let t = if caps == 2 && i == n - 2 {
            a
        } else if caps == 2 && i == n - 1 {
            b
        } else {
            SIDE
        };
        if let Some(x) = l.get_mut(f as usize) {
            *x = t as i32;
        }
    }
}

pub(crate) fn tag_primitive(m: &mut Mesh, kind: PrimitiveKind) {
    const FLAT: f32 = 1e-4;
    let faces: Vec<(u32, [f32; 3])> = m.faces().map(|f| (f.raw(), m.face_normal(f))).collect();
    let l = layer_mut(m);
    for (f, n) in faces {
        let t = match kind {
            PrimitiveKind::Cube => {
                let a = n.map(f32::abs);
                if a[1] >= a[0] && a[1] >= a[2] {
                    if n[1] > 0.0 {
                        TOP
                    } else {
                        BOTTOM
                    }
                } else if a[0] >= a[2] {
                    SIDE | if n[0] > 0.0 { RIGHT } else { LEFT }
                } else {
                    SIDE | if n[2] > 0.0 { FRONT } else { BACK }
                }
            }
            PrimitiveKind::Grid => FRONT,
            PrimitiveKind::Cylinder | PrimitiveKind::Cone => {
                if n[1] > 0.99 {
                    TOP | CAP
                } else if n[1] < -0.99 {
                    BOTTOM | CAP
                } else {
                    SIDE
                }
            }
            PrimitiveKind::Capsule => {
                if n[1] > FLAT {
                    TOP | CAP
                } else if n[1] < -FLAT {
                    BOTTOM | CAP
                } else {
                    SIDE
                }
            }
            PrimitiveKind::Circle => TOP,
            PrimitiveKind::UvSphere | PrimitiveKind::Torus | PrimitiveKind::IcoSphere => {
                if n[1] > FLAT {
                    TOP
                } else if n[1] < -FLAT {
                    BOTTOM
                } else {
                    SIDE
                }
            }
        };
        l[f as usize] = t as i32;
    }
}

/// How an edit command tags the faces it makes.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(feature = "boolean"), allow(dead_code))]
pub(crate) enum TagRule {
    /// Only inheritance (the face layer travels with the faces).
    Inherit,
    /// Caps (the new selection) gain `extruded`; side walls (new faces)
    /// lose every built-in tag and get `extrude_wall`.
    Extrude,
    /// Inset faces (the new selection) gain `inset`; the ring (new faces)
    /// keeps its face's position tags, loses op tags and gets `inset_wall`.
    Inset,
    /// The new strips and corner patches (the new selection) lose every
    /// built-in tag and get `bevel`.
    Bevel,
    /// New faces (mirrored copies) swap `left`/`right` (X), `top`/`bottom`
    /// (Y) or `front`/`back` (Z).
    Mirror(super::types::Axis),
    /// Faces from the cutter (marked with [`CUTTER_MARK`] before the op):
    /// for difference and intersection they lose every built-in tag and get
    /// `cut_wall`; a union keeps the other object's tags.
    Boolean(BooleanMode),
    /// Caps closing a cut (the new selection, e.g. bisect's fill) lose
    /// every built-in tag and get `cap`.
    Cap,
}

/// Applies `rule` after an edit. `new_faces`: faces that did not exist
/// before (empty when the op renumbered); `selected`: the op's new selection.
pub(crate) fn apply(m: &mut Mesh, rule: TagRule, new_faces: &[u32], selected: &[u32]) {
    match rule {
        TagRule::Inherit => {}
        TagRule::Extrude => {
            update(m, selected, 0, EXTRUDED);
            update(m, new_faces, ALL_BUILTIN, EXTRUDE_WALL);
        }
        TagRule::Inset => {
            update(m, selected, 0, INSET);
            update(m, new_faces, OP_TAGS, INSET_WALL);
        }
        TagRule::Bevel => update(m, selected, ALL_BUILTIN, BEVEL),
        TagRule::Cap => update(m, selected, ALL_BUILTIN, CAP),
        TagRule::Mirror(axis) => {
            use super::types::Axis;
            let (a, b) = match axis {
                Axis::X => (LEFT, RIGHT),
                Axis::Y => (TOP, BOTTOM),
                Axis::Z => (FRONT, BACK),
            };
            if new_faces.is_empty() || layer(m).is_none() {
                return;
            }
            let l = layer_mut(m);
            for &f in new_faces {
                let x = l[f as usize] as u32;
                let swapped = (x & !(a | b))
                    | if x & a != 0 { b } else { 0 }
                    | if x & b != 0 { a } else { 0 };
                l[f as usize] = swapped as i32;
            }
        }
        TagRule::Boolean(mode) => {
            let Some(l) = layer(m) else { return };
            let cut: Vec<u32> = m
                .faces()
                .map(|f| f.raw())
                .filter(|&f| l[f as usize] as u32 & CUTTER_MARK != 0)
                .collect();
            if mode == BooleanMode::Union {
                update(m, &cut, CUTTER_MARK, 0);
            } else {
                update(m, &cut, CUTTER_MARK | ALL_BUILTIN, CUT_WALL);
            }
        }
    }
}

#[cfg(feature = "boolean")]
/// Marks every face of a boolean cutter (a copy) with [`CUTTER_MARK`].
/// For a difference or intersection the cutter's user tags are dropped as
/// well: its faces become `cut_wall` and nothing else (a drill tagged
/// `handle` must not leave `handle` on the hole).
pub(crate) fn mark_cutter(m: &mut Mesh, mode: BooleanMode) {
    if mode != BooleanMode::Union {
        for n in user_names(m) {
            m.discard_attr(AttrDomain::Face, &format!("{USER_TAG_PREFIX}{n}"));
        }
    }
    let faces: Vec<u32> = m.faces().map(|f| f.raw()).collect();
    update(m, &faces, 0, CUTTER_MARK);
}
