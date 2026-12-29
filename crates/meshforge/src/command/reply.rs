//! Brief replies, for cheap agent loops: `"reply":"brief"` on a command, or
//! `set_limits` `default_reply` for the session (the CLI's default).
//! Errors are always full.
//!
//! * Each command's result shrinks to one short line:
//!   `{"op","object","ok":true}` plus `new` / `deleted` object names,
//!   `warnings`, `renumbered`, `closed`, `new_tags` (when non-empty), and the payload a command exists for
//!   (`query`, `uv`, `seams`, `pins`, `edges` (bevel), `limits`, `checkpoints`, `skeleton`, `skin` without its
//!   `detail`, `weights`, `fit`, `cloth`, `snap`, `poke_through`, `placement`, `contacts` without its `pairs`,
//!   `pose`, `hull`, `shading`, export fields, `reverted` / `reapplied`).
//! * In a batch, lines that only echo the request ([`is_echo`]: a clean
//!   `create_primitive`, `transform`, `set_material`, `delete_object`, ...)
//!   are dropped; the reply's `"applied"` counts the commands that ran and
//!   every kept line carries its `index`.
//! * The reply ends with one summary per object the command (or batch)
//!   touched, as it is now: `{"name","tris","shells","boundary_loops",
//!   "bbox"}` (of what export writes), or `{"name","deleted":true}`; and
//!   `redo` when there are steps to redo. The undo depth is left out
//!   (`"reply":"full"` results carry `history`).
//! * Size is bounded: a batch keeps its last [`BRIEF_MAX_LINES`] lines (and
//!   every line with warnings), the summary its last [`BRIEF_MAX_OBJECTS`]
//!   objects, and a `query` payload [`BRIEF_MAX_ITEMS`] entries per list; a
//!   marker `{"truncated":n,"hint":..}` says how many were left out.
//!   `glb_base64` / `stl_base64` are elided (`"reply":"full"` returns it). Errors and
//!   warnings are never cut.

use super::types::*;
use super::{mesh_tris, object_bboxes, Session, SessionObject};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::sync::Arc;

/// How results are written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplyMode {
    /// The full [`CommandResult`] (default).
    #[default]
    Full,
    /// One short line per command plus a final per-object summary (see the
    /// module docs).
    Brief,
}

/// Most command lines a brief batch reply keeps (the last ones; lines with
/// warnings are always kept).
pub const BRIEF_MAX_LINES: usize = 50;
/// Most object summaries a brief reply keeps (the last ones touched).
pub const BRIEF_MAX_OBJECTS: usize = 32;
/// Most entries per list in a brief `query` payload.
pub const BRIEF_MAX_ITEMS: usize = 32;
/// Most path points (`helix` with `"output":"path"`) a brief line lists;
/// above it the line says how many there were and keeps `path_length`.
pub const BRIEF_MAX_POINTS: usize = 64;
/// What a truncation marker tells the caller to do.
pub const TRUNCATED_HINT: &str = "reply full, or query";
/// What a brief line puts in place of `glb_base64`.
pub const GLB_ELIDED: &str = "elided: reply full";

/// The marker for `n` left-out entries.
pub(super) fn truncated_marker(n: usize) -> Value {
    json!({"truncated": n, "hint": TRUNCATED_HINT})
}

/// Payload keys kept in a brief line (what the command exists for).
const PAYLOAD: &[&str] = &[
    "query",
    "uv",
    "seams",
    "pins",
    "texel",
    "udim",
    "edges",
    "limits",
    "checkpoints",
    "glb_bytes",
    "path",
    "reverted",
    "reapplied",
    "renumbered",
    "closed",
    "text",
    "font",
    "import",
    "points",
    "path_length",
    "stl_bytes",
    "file_bytes",
    "instances",
    "material",
    "assigned_faces",
    "tagged_faces",
    "creature",
    "skeleton",
    "skin",
    "weights",
    "fit",
    "cloth",
    "snap",
    "poke_through",
    "placement",
    "contacts",
    "pose",
    "shape_keys",
    "action",
    "constraints",
    "hull",
    "shading",
    "hidden",
];

/// Significant digits of a float in a brief reply line (`"reply":"full"`
/// keeps every digit).
pub const BRIEF_SIG_DIGITS: usize = 5;
/// Significant digits in a brief `query` payload (positions, volumes, ...):
/// about what an `f32` holds. Boxes (`bbox`, `cage_bbox`, `bind_bbox`) in
/// it are rounded like the `objects` summary's, to [`BRIEF_SIG_DIGITS`] of
/// their largest extent, so `f32` noise (`0.8999998`) does not show and a
/// query box reads the same as the summary's.
pub const BRIEF_QUERY_DIGITS: usize = 7;
/// Keys whose value is a box (`[min, max]` or `{min, max, center, size}`):
/// rounded to [`BRIEF_SIG_DIGITS`] in a brief `query` payload.
const BOX_KEYS: &[&str] = &["bbox", "cage_bbox", "bind_bbox"];
/// In a brief reply, a component of a named vector (`position`, `normal`,
/// `centroid`, `center`, `size`, `min`, `max`, `bbox`, `points`) smaller
/// than this reads 0.
pub const BRIEF_VEC_EPS: f64 = 1e-6;
/// Keys whose 3-number arrays are vectors (see [`BRIEF_VEC_EPS`]).
const VEC_KEYS: &[&str] = &[
    "position",
    "positions",
    "normal",
    "normals",
    "centroid",
    "center",
    "size",
    "min",
    "max",
    "bbox",
    "cage_bbox",
    "bind_bbox",
    "points",
];

/// `x` to `digits` significant digits, written as an integer only when
/// `x` is whole (beyond `f32` noise: 0.15f32 is 0.150000006 and still
/// reads 0.15), so a rounded `12346` reads `12346.0`.
fn sig(x: f64, digits: usize) -> Value {
    if x == 0.0 {
        return json!(0);
    }
    if !x.is_finite() {
        return json!(x);
    }
    let r: f64 = format!("{:.*e}", digits - 1, x).parse().unwrap_or(x);
    if r.fract() == 0.0 && r.abs() < 1e15 && (x - x.round()).abs() <= x.abs() * 1e-6 {
        json!(r as i64)
    } else {
        json!(r)
    }
}

/// A box's corners rounded outwards (min down, max up, beyond `f32`
/// noise) to `digits` significant digits of the box's largest extent, so a
/// small part far from the origin keeps its size: a 1.2 m box at x = 12345
/// reads 12345.07..12346.27, not 12345..12347. Components under
/// [`BRIEF_VEC_EPS`] read 0. `None` when the corners are not number
/// triples.
fn round_box(lo: &Value, hi: &Value, digits: usize) -> Option<(Value, Value)> {
    let get = |v: &Value| -> Option<Vec<f64>> {
        let a = v.as_array()?;
        (a.len() == 3).then_some(())?;
        a.iter().map(Value::as_f64).collect()
    };
    let (lo, hi) = (get(lo)?, get(hi)?);
    let dec = box_decimals(&lo, &hi, digits);
    let q = 10f64.powi(-dec);
    // `f32` noise scales with the box's largest coordinate (0.25 computed
    // as 2.3 - 2.05 reads 0.24999976): a few ulps of that, at most 5% of
    // the rounding step, is read as noise.
    let mag = lo.iter().chain(&hi).map(|x| x.abs()).fold(0.0, f64::max);
    let noise = (mag * 1e-6).min(q * 0.05);
    let side = |v: &[f64], up: bool| -> Value {
        Value::Array(
            v.iter()
                .map(|&x| {
                    if x.abs() < BRIEF_VEC_EPS {
                        return json!(0);
                    }
                    let tol = noise.max(x.abs() * 2e-7);
                    let r = if up {
                        ((x - tol) / q).ceil() * q
                    } else {
                        ((x + tol) / q).floor() * q
                    };
                    let r: f64 = format!("{r:.*}", dec as usize).parse().unwrap_or(r);
                    if r == 0.0 {
                        json!(0)
                    } else if r.fract() == 0.0 && r.abs() < 1e15 && (x - x.round()).abs() <= tol {
                        json!(r as i64)
                    } else {
                        json!(r)
                    }
                })
                .collect(),
        )
    };
    Some((side(&lo, false), side(&hi, true)))
}

/// Decimal places of a box rounded to `digits` significant digits of its
/// largest extent (of its largest coordinate for a flat or empty box), at
/// most 9.
fn box_decimals(lo: &[f64], hi: &[f64], digits: usize) -> i32 {
    let extent = lo
        .iter()
        .zip(hi)
        .map(|(a, b)| (b - a).abs())
        .fold(0.0, f64::max);
    let mag = lo.iter().chain(hi).map(|x| x.abs()).fold(0.0, f64::max);
    let base = if extent > 0.0 { extent } else { mag };
    if base > 0.0 {
        (digits as i32 - 1 - base.log10().floor() as i32).clamp(0, 9)
    } else {
        0
    }
}

/// A query box `{min, max, center, size}` under a [`BOX_KEYS`] key:
/// corners by [`round_box`], `center` and `size` to the same decimal
/// places (so a small box far from the origin keeps its centre). False
/// when it has no number-triple corners.
fn round_box_object(m: &mut Map<String, Value>, digits: usize) -> bool {
    let get = |v: Option<&Value>| -> Option<Vec<f64>> {
        let a = v?.as_array()?;
        (a.len() == 3).then_some(())?;
        a.iter().map(Value::as_f64).collect()
    };
    let (Some(lo), Some(hi)) = (get(m.get("min")), get(m.get("max"))) else {
        return false;
    };
    let Some((rlo, rhi)) = round_box(&m["min"], &m["max"], digits) else {
        return false;
    };
    let dec = box_decimals(&lo, &hi, digits);
    m.insert("min".into(), rlo);
    m.insert("max".into(), rhi);
    for k in ["center", "size"] {
        if let Some(Value::Array(a)) = m.get_mut(k) {
            for x in a.iter_mut() {
                if let Some(f) = x.as_f64() {
                    *x = if f.abs() < BRIEF_VEC_EPS {
                        json!(0)
                    } else {
                        let r: f64 = format!("{f:.*}", dec as usize).parse().unwrap_or(f);
                        if r == 0.0 {
                            json!(0)
                        } else if r.fract() == 0.0 && r.abs() < 1e15 {
                            json!(r as i64)
                        } else {
                            json!(r)
                        }
                    };
                }
            }
        }
    }
    // Anything else in it (none today) at the box digits.
    for (k, x) in m.iter_mut() {
        if !matches!(k.as_str(), "min" | "max" | "center" | "size") {
            round_in(x, digits, digits, true);
        }
    }
    true
}

/// Rounds every float in `v` to `digits` significant digits; a 3-number
/// array under a [`VEC_KEYS`] key has components under [`BRIEF_VEC_EPS`]
/// read 0, and a box (`min` / `max`, or a `bbox` `[min, max]` pair) is
/// rounded outwards by [`round_box`]. Integers (ids, counts) are left
/// alone.
pub(super) fn round_floats(v: &mut Value, digits: usize) {
    round_in(v, digits, digits, false);
}

/// [`round_floats`] for a brief `query` payload: `digits` for every float
/// but the boxes under [`BOX_KEYS`], which get [`BRIEF_SIG_DIGITS`] (as in
/// the `objects` summary).
fn round_query(v: &mut Value, digits: usize) {
    round_in(v, digits, BRIEF_SIG_DIGITS, false);
}

fn round_in(v: &mut Value, digits: usize, box_digits: usize, vector: bool) {
    match v {
        Value::Number(n) if n.is_f64() => {
            *v = sig(n.as_f64().unwrap_or(0.0), digits);
        }
        Value::Array(a) => {
            let vec3 = vector && a.len() == 3 && a.iter().all(Value::is_number);
            for x in a.iter_mut() {
                if vec3 && x.as_f64().is_some_and(|f| f.abs() < BRIEF_VEC_EPS) {
                    *x = json!(0);
                } else {
                    round_in(x, digits, box_digits, vector);
                }
            }
        }
        Value::Object(m) => {
            // A query box: {min, max, center, size}.
            let mut boxed = false;
            if let (Some(lo), Some(hi)) = (m.get("min"), m.get("max")) {
                if let Some((lo, hi)) = round_box(lo, hi, digits) {
                    m.insert("min".into(), lo);
                    m.insert("max".into(), hi);
                    boxed = true;
                }
            }
            for (k, x) in m.iter_mut() {
                let vector = vector || VEC_KEYS.contains(&k.as_str());
                let is_box = BOX_KEYS.contains(&k.as_str());
                match (k.as_str(), x) {
                    ("min" | "max", _) if boxed => {}
                    // A summary or scene-row box: [[min], [max]].
                    (_, Value::Array(a))
                        if is_box && a.len() == 2 && a.iter().all(Value::is_array) =>
                    {
                        if let Some((lo, hi)) = round_box(&a[0], &a[1], box_digits) {
                            a[0] = lo;
                            a[1] = hi;
                        }
                    }
                    // A query box: {min, max, center, size}.
                    (_, x) if is_box => {
                        let done = match x {
                            Value::Object(b) => round_box_object(b, box_digits),
                            _ => false,
                        };
                        if !done {
                            round_in(x, box_digits, box_digits, true);
                        }
                    }
                    (_, x) => round_in(x, digits, box_digits, vector),
                }
            }
        }
        _ => {}
    }
}

/// Object names a result touched, in order.
pub(super) fn touched(r: &CommandResult, into: &mut Vec<String>) {
    for n in r
        .object
        .iter()
        .chain(&r.created_objects)
        .chain(&r.changed_objects)
        .chain(&r.deleted_objects)
    {
        if !into.contains(n) {
            into.push(n.clone());
        }
    }
}

/// The brief line of one result.
pub(super) fn brief_line(r: &CommandResult) -> Value {
    let mut out = Map::new();
    out.insert("op".into(), json!(r.op));
    if let Some(o) = &r.object {
        out.insert("object".into(), json!(o));
    }
    out.insert("ok".into(), json!(true));
    if !r.created_objects.is_empty() {
        out.insert("new".into(), json!(r.created_objects));
    }
    if !r.deleted_objects.is_empty() {
        out.insert("deleted".into(), json!(r.deleted_objects));
    }
    if !r.new_tags.is_empty() {
        out.insert("new_tags".into(), json!(r.new_tags));
    }
    if let Some(sel) = r.selection.as_ref().filter(|s| s.count > 0) {
        let domain = serde_json::to_value(sel.domain).unwrap_or(Value::Null);
        let key = domain.as_str().unwrap_or("elements").to_string();
        out.insert("selected".into(), json!({ key: sel.count }));
    }
    let mut full = serde_json::to_value(r).unwrap_or(Value::Null);
    if let Some(q) = full.get_mut("query") {
        cap_query(q);
        brief_counts(q);
    }
    for k in PAYLOAD {
        if let Some(v) = full.get(*k) {
            out.insert((*k).into(), v.clone());
        }
    }
    if let Some(p) = r.points.as_ref().filter(|p| p.len() > BRIEF_MAX_POINTS) {
        out.insert(
            "points".into(),
            json!(format!("elided ({}): reply full", p.len())),
        );
    }
    // Contacts: the pair list is for full replies; counts and floating stay.
    if let Some(Value::Object(c)) = out.get_mut("contacts") {
        c.remove("pairs");
    }
    // Skinning: the counts only (per-joint detail is for full replies).
    if let Some(Value::Object(skin)) = out.get_mut("skin") {
        skin.remove("detail");
    }
    if r.glb_base64.is_some() {
        out.insert("glb_base64".into(), json!(GLB_ELIDED));
    }
    if r.stl_base64.is_some() {
        out.insert("stl_base64".into(), json!(GLB_ELIDED));
    }
    if r.file_base64.is_some() {
        out.insert("file_base64".into(), json!(GLB_ELIDED));
    }
    if r.op == "export_glb" {
        if let Some(s) = full.get("stats") {
            out.insert("stats".into(), s.clone());
        }
    }
    if !r.warnings.is_empty() {
        out.insert("warnings".into(), json!(r.warnings));
    }
    // The query payload keeps more digits (positions, volumes).
    let query = out.remove("query");
    let mut out = Value::Object(out);
    round_floats(&mut out, BRIEF_SIG_DIGITS);
    if let Some(mut q) = query {
        round_query(&mut q, BRIEF_QUERY_DIGITS);
        out["query"] = q;
    }
    out
}

/// A brief `query`'s `counts`: `vertices`, `faces`, `triangles`,
/// `shells`, `boundary_loops`; `edges` is left out, and the id ranges
/// (`vertex_slots`, `face_slots`) too unless deleted ids leave holes
/// (they differ from the live counts). `evaluated` keeps its counts but
/// `edges`. `"reply":"full"` has them all.
fn brief_counts(q: &mut Value) {
    let Some(Value::Object(c)) = q.get_mut("counts") else {
        return;
    };
    c.remove("edges");
    for (slots, live) in [("vertex_slots", "vertices"), ("face_slots", "faces")] {
        if c.get(slots) == c.get(live) {
            c.remove(slots);
        }
    }
    if let Some(Value::Object(e)) = c.get_mut("evaluated") {
        e.remove("edges");
    }
}

/// Leaves a brief `query` line's `bbox` out when the reply's `objects`
/// summary (`objs`) carries the same box for that object (to its
/// rounding): the summary says it once.
pub(super) fn drop_summarized_bbox(line: &mut Value, objs: &[Value]) {
    let Some(name) = line.get("object").and_then(Value::as_str) else {
        return;
    };
    let Some(sb) = objs
        .iter()
        .find(|o| o["name"] == name)
        .and_then(|o| o.get("bbox"))
    else {
        return;
    };
    let Some(qb) = line.get("query").and_then(|q| q.get("bbox")) else {
        return;
    };
    let v3 = |v: &Value| -> Option<Vec<f64>> {
        v.as_array()?
            .iter()
            .map(Value::as_f64)
            .collect::<Option<Vec<_>>>()
    };
    let (Some(qlo), Some(qhi), Some(slo), Some(shi)) =
        (v3(&qb["min"]), v3(&qb["max"]), v3(&sb[0]), v3(&sb[1]))
    else {
        return;
    };
    let extent = qlo.iter().zip(&qhi).map(|(a, b)| b - a).fold(0.0, f64::max);
    let tol = extent * 2e-4 + 1e-6;
    let same = |a: &[f64], b: &[f64]| {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() <= tol)
    };
    if same(&qlo, &slo) && same(&qhi, &shi) {
        if let Some(Value::Object(q)) = line.get_mut("query") {
            // Keep it when it is all the query asked for (no `{}` payload).
            if q.len() > 1 {
                q.remove("bbox");
            }
        }
    }
}

/// Caps every list in a brief `query` payload at [`BRIEF_MAX_ITEMS`] and
/// says how many entries were left out.
fn cap_query(q: &mut Value) {
    let mut dropped = 0;
    let mut cap = |v: Option<&mut Value>| {
        if let Some(Value::Array(a)) = v {
            if a.len() > BRIEF_MAX_ITEMS {
                dropped += a.len() - BRIEF_MAX_ITEMS;
                a.truncate(BRIEF_MAX_ITEMS);
            }
        }
    };
    for k in ["scene", "objects", "skeletons", "faces", "vertices"] {
        cap(q.get_mut(k));
    }
    cap(q.get_mut("selection").and_then(|s| s.get_mut("ids")));
    if dropped > 0 {
        if let Some(m) = q.as_object_mut() {
            m.insert("brief_truncated".into(), truncated_marker(dropped));
        }
    }
}

/// Keys a brief line may carry and still only echo the request: the
/// object names it made or removed (the `objects` summary lists them too),
/// a material it was given, `hidden` (`set_visibility`: the summary shows
/// it), `closed` when true, the tags an edit always
/// adds (`new_tags`: `extruded`, `cut_wall`, ...), and the selection count
/// of any op but `select`. `renumbered` is news: old ids are void.
const ECHO_KEYS: &[&str] = &[
    "op",
    "object",
    "ok",
    "new",
    "deleted",
    "material",
    "assigned_faces",
    "closed",
    "selected",
    "new_tags",
    "hidden",
];

/// A brief line that says nothing the request and the `objects` summary do
/// not: no warnings, no payload; not a `select` (its count is
/// the news), an `asset` or a `vehicle` (their part tags are), an open shape (`closed` false) or a material that reached no
/// face. `cut` names the changed objects the summary had no room for (it
/// keeps the last [`BRIEF_MAX_OBJECTS`]): a line that made or removed one
/// of them is news.
pub(super) fn is_echo(line: &Value, cut: &[String]) -> bool {
    let Some(m) = line.as_object() else {
        return false;
    };
    let listed = |k: &str| {
        m.get(k).and_then(Value::as_array).is_none_or(|a| {
            a.iter()
                .all(|n| n.as_str().is_some_and(|n| !cut.iter().any(|c| c == n)))
        })
    };
    m.keys().all(|k| ECHO_KEYS.contains(&k.as_str()))
        && listed("new")
        && listed("deleted")
        && m.get("op") != Some(&json!("select"))
        // Their part tags are what the next edit selects by.
        && m.get("op") != Some(&json!("asset"))
        && m.get("op") != Some(&json!("vehicle"))
        && m.get("closed") != Some(&json!(false))
        && m.get("assigned_faces") != Some(&json!(0))
}

/// Shrinks a batch's lines: brief lines that only echo the request
/// ([`is_echo`]) are dropped, then of the rest the last
/// [`BRIEF_MAX_LINES`] are kept plus every line with warnings (a marker
/// `{"truncated":n,"hint":..}` leads the list when that cuts any). Full
/// results (`brief[i]` false) are never dropped as echoes. When anything
/// was dropped, each kept line carries its `index` in the batch and the
/// function returns true (the reply then says how many commands ran).
pub(super) fn collapse_lines(lines: &mut Vec<Value>, brief: &[bool], cut: &[String]) -> bool {
    let kept: Vec<(usize, Value)> = std::mem::take(lines)
        .into_iter()
        .enumerate()
        .filter(|(i, l)| !(brief.get(*i).copied().unwrap_or(false) && is_echo(l, cut)))
        .collect();
    let total = brief.len();
    let tail = kept.len().saturating_sub(BRIEF_MAX_LINES);
    let mut out = Vec::with_capacity(kept.len().min(BRIEF_MAX_LINES) + 1);
    let mut capped = 0;
    for (k, (i, mut l)) in kept.into_iter().enumerate() {
        if k >= tail || l.get("warnings").is_some() {
            if let Some(m) = l.as_object_mut() {
                m.insert("index".into(), json!(i));
            }
            out.push(l);
        } else {
            capped += 1;
        }
    }
    let dropped = out.len() < total;
    if !dropped {
        // Nothing left out: the lines stay as they were, without indices.
        for l in out.iter_mut() {
            if let Some(m) = l.as_object_mut() {
                m.remove("index");
            }
        }
    }
    if capped > 0 {
        out.insert(0, truncated_marker(capped));
    }
    *lines = out;
    dropped
}

impl Session {
    /// The final summary of `names` (objects the results named) that the
    /// call changed, against `before` (the objects as the call found
    /// them): one entry per object made or whose mesh, modifiers, pose or
    /// visibility changed
    /// (a rotation or a UV edit counts even when the entry reads the
    /// same; so does an object whose boolean operand changed), and
    /// `{"name","deleted":true}` for one that is gone now. An
    /// object made and removed in the same call is listed (as deleted)
    /// only when a command gave it its `"name"` (`named`). Also returns
    /// the names the summary had no room for (it keeps the last
    /// [`BRIEF_MAX_OBJECTS`]).
    pub(super) fn brief_summary(
        &self,
        names: &[String],
        before: &[Arc<SessionObject>],
        named: &[String],
    ) -> (Vec<Value>, Vec<String>) {
        let mut objs = Vec::new();
        let mut listed = Vec::new();
        for n in names {
            let old = before.iter().find(|o| &o.name == n);
            let now = self.objects.iter().find(|o| &o.name == n);
            let entry = match (old, now) {
                (None, None) if named.contains(n) => json!({"name": n, "deleted": true}),
                (None, None) => continue,
                (Some(_), None) => json!({"name": n, "deleted": true}),
                (Some(a), Some(b))
                    if !self.rebound.contains(n)
                        && (Arc::ptr_eq(a, b)
                            || (a.mesh == b.mesh
                                && a.modifiers.entries() == b.modifiers.entries()
                                && a.pose == b.pose
                                && a.hidden == b.hidden
                                && a.node == b.node)) =>
                {
                    continue
                }
                (_, Some(o)) => summary_entry(o),
            };
            objs.push(entry);
            listed.push(n.clone());
        }
        let mut cut = Vec::new();
        if objs.len() > BRIEF_MAX_OBJECTS {
            let n = objs.len() - BRIEF_MAX_OBJECTS;
            objs.drain(..n);
            cut = listed.drain(..n).collect();
            objs.insert(0, truncated_marker(n));
        }
        (objs, cut)
    }
}

/// One object's summary entry: `tris`, `shells`, `boundary_loops`, `bbox`
/// (of what export writes: the bind pose), `hidden: true` when it is hidden
/// from export (`set_visibility`), and `posed: true` when the object has a
/// pose (`query` `bbox` gives the posed box under `pose`).
fn summary_entry(o: &SessionObject) -> Value {
    let kind = o.content().kind();
    if kind != "mesh" {
        let mut m = Map::new();
        m.insert("name".into(), json!(o.name));
        m.insert("kind".into(), json!(kind));
        match o.shared() {
            Some((_, items)) => {
                if let Some(x) = items {
                    m.insert("instances".into(), json!(x.len()));
                }
                let s = o.shared_stats().unwrap_or_default();
                m.insert("tris".into(), json!(s.tris));
                if let Some(b) = s.bbox {
                    m.insert("bbox".into(), json!([b.min.map(f64::from), b.max.map(f64::from)]));
                }
            }
            None => {
                m.insert("at".into(), json!(o.frame().t));
            }
        }
        if o.hidden {
            m.insert("hidden".into(), json!(true));
        }
        let mut v = Value::Object(m);
        round_floats(&mut v, BRIEF_SIG_DIGITS);
        return v;
    }
    // Topology counts only: the evaluated stack read in place.
    let view = o.evaluated_view();
    let ev = view.topology();
    let mut m = Map::new();
    m.insert("name".into(), json!(o.name));
    m.insert("tris".into(), json!(mesh_tris(ev)));
    m.insert("shells".into(), json!(ev.shell_ids().1));
    m.insert("boundary_loops".into(), json!(ev.boundary_loops().len()));
    if let (Some(b), _) = object_bboxes(o) {
        m.insert(
            "bbox".into(),
            json!([
                b.min.iter().map(|&x| x as f64).collect::<Vec<_>>(),
                b.max.iter().map(|&x| x as f64).collect::<Vec<_>>()
            ]),
        );
    }
    if o.hidden {
        m.insert("hidden".into(), json!(true));
    }
    if o.pose.is_some() {
        m.insert("posed".into(), json!(true));
    }
    let mut v = Value::Object(m);
    round_floats(&mut v, BRIEF_SIG_DIGITS);
    v
}
