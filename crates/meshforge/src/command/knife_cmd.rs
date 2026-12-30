//! `knife` and `knife_project`.

use super::edit_c::direction;
use super::edit_ops::OpOutcome;
use super::types::*;
use super::{finite3, Saved, Session};
use crate::math::Scalar;
use crate::mesh::Mesh;
use crate::ops::{
    knife_project, knife_project_mesh, knife_surface, KnifeError, KnifeOptions,
    KnifeProjectOptions, KnifeResult, MAX_KNIFE_CROSSINGS, MAX_KNIFE_PIECES, MAX_KNIFE_POINTS,
};

const DIRECTION_HINT: &str = "the way you look, e.g. [0, -1, 0] from above";

/// The remedy where coordinates are too coarse for the cut.
const FAR: &str =
    "the mesh is far from the scene's origin for its size: move it nearer, cut, move it back";
/// The same where the threshold given is.
const WIDE: &str = "the threshold is large for the mesh: give a smaller one, or none";

fn knife_error(op: &str, e: KnifeError, remedy: Option<&str>) -> CommandError {
    match e {
        KnifeError::PointCount(n) if op == "knife_project" => CommandError::invalid_with(
            "cutter",
            format!("has an outline of {n} edges, at most {MAX_KNIFE_POINTS} are cut"),
            format!("an outline of at most {MAX_KNIFE_POINTS} edges"),
            "decimate or dissolve the cutter first",
        ),
        KnifeError::TooComplex => CommandError::invalid_with(
            if op == "knife" { "points" } else { "cutter" },
            KnifeError::TooComplex.to_string(),
            format!("at most {MAX_KNIFE_PIECES} pieces and {MAX_KNIFE_CROSSINGS} self-crossings, and in one face about 10,000 separate outlines (fewer if they are tangled or have loose ends to join)"),
            "use a simpler line, or cut it in several steps",
        ),
        KnifeError::PointCount(n) => CommandError::invalid_with(
            "points",
            format!("needs 2 to {MAX_KNIFE_POINTS} points (3 if closed), got {n}"),
            format!("2..={MAX_KNIFE_POINTS} points"),
            "the line runs from point to point; closed joins the last to the first",
        ),
        KnifeError::OffSurface(i) => CommandError::invalid_with(
            "points",
            format!("the way over the surface from point {i} to the next runs into an open border or a fold"),
            "points joined over the surface",
            match remedy {
                Some(FAR) => "the mesh is far from the scene's origin for its size, so narrow parts of it may be lost: move it nearer, cut, move it back; or give direction to project the line instead",
                _ => "add points in between, or give direction to project the line instead",
            },
        ),
        KnifeError::NothingInside => CommandError::invalid_with(
            "points",
            "the closed line has next to nothing on one side: it runs there and back, is all at one place, or follows the object's border",
            "a closed line round an area wider than about 12 snapping distances (threshold)",
            "move the points apart, give a smaller threshold, or leave out closed to cut along the line once",
        ),
        KnifeError::TooSmall => CommandError::invalid_with(
            "cutter",
            "its outline is narrower than the snapping distance (threshold, or the rounding of coordinates far from the origin)",
            "a cutter wider than the snapping distance",
            remedy.unwrap_or("use a larger cutter"),
        ),
        KnifeError::NoOutline => CommandError::invalid_with(
            "cutter",
            "has no outline seen from this direction (a flat cutter seen from its side)",
            "a cutter facing along direction",
            "turn the cutter or change direction",
        ),
        e => super::edit_ops::failed("knife", e),
    }
}

impl Session {
    #[inline(never)]
    pub(super) fn knife_cmd(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        match cmd {
            Command::Knife {
                object,
                points,
                closed,
                direction: dir,
                through,
                ends,
                threshold,
            } => {
                let idx = self.require(&object)?;
                for p in &points {
                    finite3("points", *p)?;
                }
                let threshold = check_threshold(threshold)?;
                let ends = ends.unwrap_or_default().into();
                match dir {
                    Some(d) => {
                        let o = KnifeProjectOptions {
                            direction: direction("direction", d, DIRECTION_HINT)?,
                            through,
                            closed,
                            ends,
                            threshold,
                        };
                        self.knife_run(tx, op, idx, (o.threshold, 6.72), |m| {
                            knife_project(m, &points, &o)
                        })
                    }
                    None => {
                        if through {
                            return Err(CommandError::invalid_with(
                                "through",
                                "only applies with direction",
                                "a direction to project along",
                                "without direction the line runs over the surface",
                            ));
                        }
                        let o = KnifeOptions {
                            closed,
                            ends,
                            threshold,
                        };
                        self.knife_run(tx, op, idx, (o.threshold, 5.72), |m| {
                            knife_surface(m, &points, &o)
                        })
                    }
                }
            }
            Command::KnifeProject {
                object,
                cutter,
                direction: dir,
                through,
                threshold,
            } => {
                let idx = self.require(&object)?;
                let ci = self.require(&cutter)?;
                if ci == idx {
                    return Err(CommandError::invalid(
                        "cutter",
                        "must be another object than the one being cut",
                    ));
                }
                let o = KnifeProjectOptions {
                    direction: direction("direction", dir, DIRECTION_HINT)?,
                    through,
                    closed: true,
                    threshold: check_threshold(threshold)?,
                    ..Default::default()
                };
                let c = self.objects[ci].clone();
                self.knife_run(tx, op, idx, (o.threshold, 7.72), |m| {
                    knife_project_mesh(m, &c.mesh, &o)
                })
            }
            _ => unreachable!("knife_cmd gets knife or knife_project"),
        }
    }

    /// Runs a cut. The budget was checked against the predicted counts
    /// before; the real ones are held to the limits here as well.
    fn knife_run(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        idx: usize,
        // (And how far off a point may be, in snapping distances: the margins
        // of the check in ops/knife.)
        (threshold, margin): (Option<f32>, f64),
        cut: impl FnOnce(&mut Mesh) -> Result<KnifeResult, KnifeError>,
    ) -> Result<CommandResult, CommandError> {
        let limit = self.max_faces();
        let before = self.objects[idx].mesh.num_faces() as u64;
        let (total, max_total) = (self.total_faces(), self.max_total_faces());
        self.run_edit(tx, op, idx, |m| {
            let coarse = crate::ops::knife_is_coarse(m, threshold);
            let remedy = coarse.map(|x| if x.0 { FAR } else { WIDE });
            let size = m.bounding_box().map_or(0.0, |b| {
                b.size().into_iter().fold(0.0f32, Scalar::max)
            });
            let r = cut(m).map_err(|e| knife_error(op, e, remedy))?;
            let n = m.num_faces() as u64;
            let (over, total) = (n > limit, (total + n).saturating_sub(before));
            if (over || total > max_total) && r.split_faces > 0 {
                return Err(CommandError::BudgetExceeded {
                    op: op.into(),
                    estimated_faces: if over { n } else { total },
                    limit: if over { limit } else { max_total },
                    limit_kind: Some(if over { "object" } else { "total" }.into()),
                    field: Some(if op == "knife" { "points" } else { "cutter" }.into()),
                    hint: if over {
                        "cut a smaller mesh (decimate first), or raise max_faces with set_limits"
                    } else {
                        "delete or decimate objects you no longer need, or raise max_total_faces with set_limits"
                    }
                        .into(),
                });
            }
            let mut warnings = Vec::new();
            if let Some((true, thr)) = coarse {
                // (Two digits that count.)
                let off = margin * thr;
                let (mut digits, mut x) = (0, off);
                while x < 10.0 && digits < 9 {
                    (digits, x) = (digits + 1, 10.0 * x);
                }
                warnings.push(format!(
                    "{op}: the mesh is far from the scene's origin for its size, so points of the cut can be off by up to about {off:.digits$} units; move it to the origin, cut, move it back, or give a larger threshold if a rough cut will do"
                ));
            }
            if r.trimmed > 0 {
                warnings.push(format!(
                    "{op}: {} end(s) of the line inside a face were trimmed back to its last crossing (a face cannot hold a loose edge){}",
                    r.trimmed,
                    if op == "knife" {
                        "; ends: \"extend\" carries them on to the face's outline, \"join\" keeps them"
                    } else {
                        ""
                    }
                ));
            }
            if r.doubled > 0 {
                warnings.push(format!(
                    "{op}: {} stretch(es) of the line that run there and back inside a face were left out, as they part nothing; draw the line there once, or close it round an area",
                    r.doubled
                ));
            }
            if r.narrow > 0 {
                warnings.push(format!(
                    "{op}: {} part(s) are narrower than the snapping distance, slivers where the line crosses itself at a narrow angle or passes close to a corner or edge; {}",
                    r.narrow,
                    remedy.unwrap_or("undo and move the line a little, or give a larger threshold so that it snaps")
                ));
            }
            if r.unsure > 0 {
                warnings.push(format!(
                    "{op}: in {} place(s) it is not clear how the line goes on (as where faces seen edge-on join its pieces in more ways than one), so a piece of it may be missing there; look at the result, or undo and turn the direction or move the line a little",
                    r.unsure
                ));
            }
            if r.either > 0 {
                warnings.push(format!(
                    "{op}: {} step(s) of the line lead to a place that faces the opposite way, so the line could go round either side and took the shorter; add a point in between to say which",
                    r.either
                ));
            }
            if r.moved > 0.01 * size {
                warnings.push(format!(
                    "{op}: the surface of a bent face moved by up to {:.1}% of the object's size, as its parts are split into triangles another way; undo and triangulate those faces first to keep it",
                    100.0 * r.moved / size
                ));
            }
            if r.split_faces == 0 {
                warnings.push(format!(
                    "{op}: no face was split (the line misses the object, runs along its edges, or stays inside one face)"
                ));
            }
            Ok(OpOutcome {
                select_faces: (!r.inside.is_empty()).then_some(r.inside),
                edges: Some(r.cut_edges.len()),
                warnings,
                ..Default::default()
            })
        })
    }
}

fn check_threshold(t: Option<f32>) -> Result<Option<f32>, CommandError> {
    match t {
        Some(t) if !(t.is_finite() && (0.0..=1e9).contains(&t)) => Err(CommandError::invalid_with(
            "threshold",
            format!("must be in 0..=1e9, got {t}"),
            "0..=1e9",
            "the default is 5 millionths of the object's size",
        )),
        t => Ok(t),
    }
}
