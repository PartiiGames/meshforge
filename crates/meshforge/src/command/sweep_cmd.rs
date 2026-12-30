//! `sweep` and `pipe` (alias `tube`): new objects swept along a path
//! (`meshforge::ops::sweep`).

use super::types::*;
use super::{Saved, Session};
use crate::ops::sweep::{circle_profile, sweep, SweepError, SweepOptions, TightTurns};
use std::collections::BTreeMap;

const MAX_PIPE_SEGMENTS: u32 = 4096;

fn to_cmd_err(e: SweepError) -> CommandError {
    CommandError::invalid_with(e.field, e.reason, e.valid, e.hint)
}

impl Session {
    #[inline(never)]
    pub(super) fn sweep_cmd(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let circle;
        let hole;
        let (name, base, opts) = match &cmd {
            Command::Sweep {
                profile,
                path,
                name,
                closed,
                smooth,
                twist_deg,
                scale,
                caps,
                up,
                tight_turns,
            } => {
                let mut o = SweepOptions::new(profile, path);
                o.closed = *closed;
                o.smooth = smooth.unwrap_or(0);
                o.twist_deg = twist_deg.unwrap_or(0.0);
                o.scale = scale.map_or([1.0; 2], SweepScale::ends);
                o.caps = caps.unwrap_or(true);
                o.up = *up;
                o.tight_turns = match tight_turns {
                    Some(TightTurnsArg::Warn) => TightTurns::Warn,
                    _ => TightTurns::Clamp,
                };
                (name.clone(), "sweep", o)
            }
            Command::Pipe {
                path,
                radius,
                name,
                inner_radius,
                segments,
                closed,
                smooth,
                scale,
                caps,
                tight_turns,
            } => {
                if !(radius.is_finite() && *radius > 0.0 && super::in_coord_range(*radius)) {
                    return Err(CommandError::invalid_with(
                        "radius",
                        format!("must be a positive number up to 1e9, got {radius}"),
                        "> 0 and <= 1e9",
                        "the pipe's outer radius in scene units, e.g. 0.05",
                    ));
                }
                let segs = segments.unwrap_or(super::budget::DEF_SEGMENTS);
                if !(3..=MAX_PIPE_SEGMENTS).contains(&segs) {
                    return Err(CommandError::invalid_with(
                        "segments",
                        format!("must be 3..={MAX_PIPE_SEGMENTS}, got {segs}"),
                        format!("3 <= segments <= {MAX_PIPE_SEGMENTS}"),
                        "8 to 16 is typical for props",
                    ));
                }
                circle = circle_profile(*radius, segs);
                let mut o = SweepOptions::new(&circle, path);
                if let Some(ir) = inner_radius {
                    if !(ir.is_finite() && *ir > 0.0 && ir < radius) {
                        return Err(CommandError::invalid_with(
                            "inner_radius",
                            format!("must be above 0 and below radius ({radius}), got {ir}"),
                            format!("0 < inner_radius < {radius}"),
                            "the wall thickness is radius - inner_radius; omit inner_radius for a solid rod",
                        ));
                    }
                    hole = circle_profile(*ir, segs);
                    o.inner = Some(&hole);
                }
                o.closed = *closed;
                o.smooth = smooth.unwrap_or(0);
                o.scale = scale.map_or([1.0; 2], SweepScale::ends);
                o.caps = caps.unwrap_or(true);
                o.tight_turns = match tight_turns {
                    Some(TightTurnsArg::Warn) => TightTurns::Warn,
                    _ => TightTurns::Clamp,
                };
                (name.clone(), "pipe", o)
            }
            _ => unreachable!("sweep_cmd gets sweep or pipe"),
        };
        if let Some(n) = &name {
            self.check_new_name(n)?;
        }
        let out = sweep(&opts).map_err(to_cmd_err)?;
        let name = name.unwrap_or_else(|| self.unique_name(base));
        // Face tags (selectable with {"tag":...}): outer walls `side`, the
        // hollow pipe's inner wall `inner`, the ends `cap` plus `cap_start`
        // / `cap_end`. Faces are built in that order.
        let mut mesh = out.mesh;
        let range = |r: [u32; 2]| (r[0]..r[0] + r[1]).collect::<Vec<u32>>();
        let side = range(out.side);
        let (outer, inner) = if opts.inner.is_some() {
            side.split_at(side.len() / 2)
        } else {
            (&side[..], &[][..])
        };
        super::tags::set(&mut mesh, outer, "side", true);
        super::tags::set(&mut mesh, inner, "inner", true);
        for (r, name) in [(out.cap_start, "cap_start"), (out.cap_end, "cap_end")] {
            let f = range(r);
            super::tags::set(&mut mesh, &f, "cap", true);
            super::tags::set(&mut mesh, &f, name, true);
        }
        self.insert_object(tx, name.clone(), mesh, None);
        let new = self.objects.len() - 1;
        self.obj_mut(new).uv0_generated = true;
        let mut res = self.base_result(op, new);
        res.created_objects = vec![name.clone()];
        res.changed_objects = vec![name];
        let mut g = BTreeMap::new();
        if opts.inner.is_some() {
            let half = out.side[1] / 2;
            g.insert("side".to_string(), [out.side[0], half]);
            g.insert("inner".to_string(), [out.side[0] + half, half]);
        } else {
            g.insert("side".to_string(), out.side);
        }
        if out.cap_start[1] > 0 {
            g.insert("cap_start".to_string(), out.cap_start);
            g.insert("cap_end".to_string(), out.cap_end);
        }
        res.face_groups = Some(g);
        res.warnings = out.warnings;
        let caps_asked = matches!(
            cmd,
            Command::Sweep { caps: Some(true), .. } | Command::Pipe { caps: Some(true), .. }
        );
        if out.closed && caps_asked {
            res.warnings
                .push("caps: a closed path has no ends, so caps was ignored".into());
        }
        Ok(res)
    }
}
