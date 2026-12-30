//! Cutting commands: `bisect` (plane cut, clear, fill).

use super::edit_ops::{failed, OpOutcome};
use super::types::*;
use super::{finite3, tags, Saved, Session};
use crate::math::length;
use crate::ops::{bisect, BisectError, BisectOptions, DEFAULT_BISECT_THRESHOLD};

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
    #[inline(never)]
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
                            "bisect: {} face(s) cross the plane but could not be split (too far from flat, or lying in the plane with threshold 0); they were left whole (or deleted with a cleared side)",
                            r.unsplit_faces
                        ));
                    }
                    if r.loops_into_holes > 0 {
                        warnings.push(format!(
                            "bisect: {} cut loop(s) were left open because they run into a hole the object already had; fill the hole first, or close the loop with fill",
                            r.loops_into_holes
                        ));
                    }
                    if r.unchecked_caps > 0 {
                        warnings.push(format!(
                            "bisect: {} cap(s) could not be checked for folds (too many vertices, or edges too close together to tell); look at the cap if the object passes through itself there, and move a small object that is far from the origin nearer to it",
                            r.unchecked_caps
                        ));
                    }
                    let unfilled = r.unfilled_loops - r.loops_into_holes;
                    if unfilled > 0 {
                        warnings.push(format!(
                            "bisect: {} cut loop(s) could not be filled without folds (the outline crosses itself or lies on top of itself within rounding, or a hole lies outside every outline); query validate shows the open boundary. Where the object does not pass through itself, moving the plane slightly or raising threshold usually helps",
                            unfilled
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
            _ => unreachable!("cut_cmd gets bisect"),
        }
    }
}
