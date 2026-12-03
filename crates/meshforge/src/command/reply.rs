//! Brief replies, for cheap agent loops: `"reply":"brief"` on a command, or
//! `set_limits` `default_reply` for the session (the CLI's default for
//! batches). Errors are always full.
//!
//! * Each command's result shrinks to one short line:
//!   `{"op","object","ok":true}` plus `new` / `deleted` object names,
//!   `warnings`, `renumbered`, `closed`, `new_tags` (when non-empty), and the payload a command exists for
//!   (`query`, `uv`, `limits`, `checkpoints`, `skeleton`, `skin` without its
//!   `detail`, export fields, `reverted` / `reapplied`).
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
use super::{mesh_tris, object_bboxes, Session};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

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
    "material",
    "assigned_faces",
    "tagged_faces",
    "skeleton",
    "skin",
];

fn round4(x: f32) -> Value {
    let r = ((x as f64) * 1e4).round() / 1e4;
    if r.fract() == 0.0 && r.abs() < 1e15 {
        json!(r as i64)
    } else {
        json!(r)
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
    if r.op == "export_glb" {
        if let Some(s) = full.get("stats") {
            out.insert("stats".into(), s.clone());
        }
    }
    if !r.warnings.is_empty() {
        out.insert("warnings".into(), json!(r.warnings));
    }
    Value::Object(out)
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
    for k in ["objects", "skeletons", "faces", "vertices"] {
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
/// a material it was given, `closed` when true, the tags an edit always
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
];

/// A brief line that says nothing the request and the `objects` summary do
/// not: no warnings, no payload; not a `select` (its count is
/// the news), an open shape (`closed` false) or a material that reached no
/// face. `shown` names the objects the reply's summary lists: a line that
/// made or removed an object the summary leaves out (it keeps the last
/// [`BRIEF_MAX_OBJECTS`]) is news.
pub(super) fn is_echo(line: &Value, shown: &[&str]) -> bool {
    let Some(m) = line.as_object() else {
        return false;
    };
    let listed = |k: &str| {
        m.get(k).and_then(Value::as_array).is_none_or(|a| {
            a.iter()
                .all(|n| n.as_str().is_some_and(|n| shown.contains(&n)))
        })
    };
    m.keys().all(|k| ECHO_KEYS.contains(&k.as_str()))
        && listed("new")
        && listed("deleted")
        && m.get("op") != Some(&json!("select"))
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
pub(super) fn collapse_lines(lines: &mut Vec<Value>, brief: &[bool], touched: &[String]) -> bool {
    let shown: Vec<&str> = touched
        .iter()
        .rev()
        .take(BRIEF_MAX_OBJECTS)
        .map(String::as_str)
        .collect();
    let kept: Vec<(usize, Value)> = std::mem::take(lines)
        .into_iter()
        .enumerate()
        .filter(|(i, l)| !(brief.get(*i).copied().unwrap_or(false) && is_echo(l, &shown)))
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
    /// The final summary of `names` (objects the results named): one entry
    /// per object, `{"name","deleted":true}` for one that is gone now.
    pub(super) fn brief_summary(&self, names: &[String]) -> Value {
        let mut objs = Vec::new();
        for n in names {
            match self.object(n) {
                None => objs.push(json!({"name": n, "deleted": true})),
                Some(o) => {
                    let ev = o.evaluated();
                    let mut m = Map::new();
                    m.insert("name".into(), json!(n));
                    m.insert("tris".into(), json!(mesh_tris(&ev)));
                    m.insert("shells".into(), json!(ev.shell_ids().1));
                    m.insert("boundary_loops".into(), json!(ev.boundary_loops().len()));
                    if let (Some(b), _) = object_bboxes(o) {
                        m.insert(
                            "bbox".into(),
                            json!([
                                b.min.iter().map(|&x| round4(x)).collect::<Vec<_>>(),
                                b.max.iter().map(|&x| round4(x)).collect::<Vec<_>>()
                            ]),
                        );
                    }
                    objs.push(Value::Object(m));
                }
            }
        }
        if objs.len() > BRIEF_MAX_OBJECTS {
            let n = objs.len() - BRIEF_MAX_OBJECTS;
            objs.drain(..n);
            objs.insert(0, truncated_marker(n));
        }
        Value::Array(objs)
    }
}
