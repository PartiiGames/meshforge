//! Cutting commands: `bisect` (plane cut, clear, fill) and `knife` (a
//! polyline projected onto the object).

use super::edit_ops::{failed, OpOutcome};
use super::types::*;
use super::{finite3, tags, Saved, Session};
use crate::math::length;
use crate::ops::{
    bisect, knife_project, BisectError, BisectOptions, KnifeError, KnifeOptions,
    DEFAULT_BISECT_THRESHOLD, DEFAULT_KNIFE_THRESHOLD, MAX_KNIFE_POINTS,
};

/// A non-zero finite direction within the coordinate limit.
fn direction(field: &str, v: [f32; 3]) -> Result<[f32; 3], CommandError> {
    let v = finite3(field, v)?;
    if length(v) <= 1e-20 {
        return Err(CommandError::invalid_with(
            field,
            "must not be [0, 0, 0]",
            "a non-zero vector",
            "e.g. [0, 1, 0] for a horizontal plane (Y is up)",
        ));
    }
    Ok(v)
}

impl Session {
    pub(super) fn cut_cmd(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        match cmd {
            Command::Bisect {
                object,
                point,
                normal,
                fill,
                clear_inner,
                clear_outer,
                threshold,
            } => {
                let idx = self.require(&object)?;
                let point = finite3("point", point.unwrap_or([0.0; 3]))?;
                let normal = direction("normal", normal)?;
                let threshold = threshold.unwrap_or(DEFAULT_BISECT_THRESHOLD);
                if !(threshold.is_finite() && (0.0..=1e9).contains(&threshold)) {
                    return Err(CommandError::invalid_with(
                        "threshold",
                        format!("must be in 0..=1e9, got {threshold}"),
                        "0..=1e9",
                        "the default 0.0001 snaps vertices that are almost on the plane",
                    ));
                }
                let opts = BisectOptions {
                    fill,
                    clear_inner,
                    clear_outer,
                    threshold,
                };
                let mut notes = Vec::new();
                if fill && !(clear_inner ^ clear_outer) {
                    notes.push(if clear_inner {
                        "bisect: fill needs exactly one side cleared; both were cleared, so there is nothing to fill".to_string()
                    } else {
                        "bisect: fill only closes the cut when one side is cleared (clear_inner or clear_outer); the mesh was only cut".to_string()
                    });
                }
                let rule = if fill {
                    tags::TagRule::Cap
                } else {
                    tags::TagRule::Inherit
                };
                let mut res = self.run_edit_tagged(tx, op, idx, rule, |m| {
                    let r = bisect(m, point, normal, &opts).map_err(|e| match e {
                        BisectError::BadNormal => {
                            CommandError::invalid("normal", "must be a non-zero vector")
                        }
                        e => failed("bisect", e),
                    })?;
                    let mut warnings = Vec::new();
                    if r.new_vertices.is_empty() && r.cut_edges.is_empty() && r.removed_faces == 0 {
                        warnings.push(
                            "bisect: the plane does not cross the object; nothing changed (check point and normal)".to_string(),
                        );
                    }
                    if r.unsplit_faces > 0 {
                        warnings.push(format!(
                            "bisect: {} face(s) cross the plane but are too far from flat to split; they were left whole (or deleted with a cleared side)",
                            r.unsplit_faces
                        ));
                    }
                    if r.unfilled_loops > 0 {
                        warnings.push(format!(
                            "bisect: {} cut loop(s) could not be filled (a loop touching itself, or a hole outside every outline); query validate shows the open boundary",
                            r.unfilled_loops
                        ));
                    }
                    Ok(OpOutcome {
                        select_faces: (!r.fill_faces.is_empty()).then_some(r.fill_faces),
                        warnings,
                        ..Default::default()
                    })
                })?;
                res.warnings.extend(notes);
                Ok(res)
            }
            Command::Knife {
                object,
                points,
                direction: dir,
                closed,
                through,
                threshold,
            } => {
                let idx = self.require(&object)?;
                let need = if closed { 3 } else { 2 };
                if points.len() < need || points.len() > MAX_KNIFE_POINTS {
                    return Err(CommandError::invalid_with(
                        "points",
                        format!(
                            "needs {need} to {MAX_KNIFE_POINTS} points, got {}",
                            points.len()
                        ),
                        format!("{need}..={MAX_KNIFE_POINTS} points"),
                        "e.g. [[-1,0.5,1],[1,0.5,1]] cuts straight across the front at height 0.5",
                    ));
                }
                for p in &points {
                    finite3("points", *p)?;
                }
                let dir = direction("direction", dir.unwrap_or([0.0, 0.0, -1.0]))?;
                let threshold = threshold.unwrap_or(DEFAULT_KNIFE_THRESHOLD);
                if !(threshold.is_finite() && (0.0..=1e9).contains(&threshold)) {
                    return Err(CommandError::invalid_with(
                        "threshold",
                        format!("must be in 0..=1e9, got {threshold}"),
                        "0..=1e9",
                        "the default 0.00001 uses a vertex the line passes almost through instead of splitting next to it",
                    ));
                }
                let opts = KnifeOptions {
                    direction: dir,
                    closed,
                    through: through.unwrap_or(true),
                    threshold,
                };
                self.run_edit(tx, op, idx, |m| {
                    let r = knife_project(m, &points, &opts).map_err(|e| match e {
                        KnifeError::ZeroDirection => {
                            CommandError::invalid("direction", "must be a non-zero vector")
                        }
                        e => failed("knife", e),
                    })?;
                    let mut warnings = Vec::new();
                    if r.split_faces == 0 {
                        warnings.push(
                            "knife: the line crosses no face from one edge to another; nothing was cut (seen along direction, the points must run across the object)".to_string(),
                        );
                    }
                    if r.dangling > 0 {
                        warnings.push(format!(
                            "knife: {} stretch(es) of the line end inside a face and were not cut (a face cannot hold a loose edge); start and end the line outside the object, or use closed: true",
                            r.dangling
                        ));
                    }
                    Ok(OpOutcome {
                        warnings,
                        ..Default::default()
                    })
                })
            }
            _ => unreachable!("cut_cmd gets bisect or knife"),
        }
    }
}
