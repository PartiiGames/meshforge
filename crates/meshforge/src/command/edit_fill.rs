//! Closing and joining open boundaries: `bridge`, `fill`, `grid_fill`.

use super::edit_ops::{failed, OpOutcome};
use super::types::*;
use super::{select, Saved, Session};
use crate::handles::{FaceId, HalfEdgeId, VertId};
use crate::ops::{
    bridge_faces, bridge_loops, fill_fan, fill_holes, grid_fill, BridgeError, BridgeOptions,
    MAX_BRIDGE_CUTS, MAX_TRIANGULATED_LOOP,
};

/// What `bridge` joins, resolved before the edit.
enum BridgeTarget {
    Loops(HalfEdgeId, HalfEdgeId),
    Faces(Vec<FaceId>),
}
use crate::Mesh;

/// One boundary half-edge per open loop, in slot order.
pub(crate) fn open_loops(m: &Mesh) -> Vec<HalfEdgeId> {
    m.boundary_loops().into_iter().map(|l| l[0]).collect()
}

/// The boundary half-edge leaving vertex `v` (checked alive), or an
/// `invalid_argument` naming `field` if `v` is not on an open boundary.
fn loop_at(m: &Mesh, name: &str, field: &str, v: u32) -> Result<HalfEdgeId, CommandError> {
    select::check_vertices(m, name, &[v])?;
    m.vertex_outgoing(VertId::new(v))
        .find(|&h| m.is_boundary_halfedge(h))
        .ok_or_else(|| {
            CommandError::invalid_with(
                field,
                format!("vertex {v} is not on an open boundary"),
                "a vertex on an open edge loop",
                "query with include [\"counts\"] shows boundary_loops; delete faces first to open a hole",
            )
        })
}

/// Length of the loop through boundary half-edge `h`.
pub(crate) fn loop_len(m: &Mesh, h: HalfEdgeId) -> usize {
    m.loop_halfedges(h).count()
}

impl Session {
    pub(super) fn fill_cmd(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        match cmd {
            Command::Bridge {
                object,
                loops,
                faces,
                cuts,
                twist,
            } => {
                let idx = self.require(&object)?;
                if loops.is_some() && faces.is_some() {
                    return Err(CommandError::invalid_with(
                        "faces",
                        "give loops or faces, not both",
                        "loops: [a, b], or faces: [...]",
                        "loops joins two open boundaries; faces deletes two face regions and joins the holes",
                    ));
                }
                let cuts = cuts.unwrap_or(0);
                if cuts > MAX_BRIDGE_CUTS {
                    return Err(CommandError::invalid_with(
                        "cuts",
                        format!("must be in 0..={MAX_BRIDGE_CUTS}, got {cuts}"),
                        format!("0..={MAX_BRIDGE_CUTS}"),
                        "",
                    ));
                }
                let opts = BridgeOptions {
                    cuts,
                    twist: twist.unwrap_or(0),
                };
                let o = &self.objects[idx];
                let target = match (loops, faces) {
                    (Some([va, vb]), _) => BridgeTarget::Loops(
                        loop_at(&o.mesh, &o.name, "loops", va)?,
                        loop_at(&o.mesh, &o.name, "loops", vb)?,
                    ),
                    (None, Some(fs)) => BridgeTarget::Faces(
                        self.resolve_faces(idx, Some(fs))?
                            .into_iter()
                            .map(FaceId::new)
                            .collect(),
                    ),
                    (None, None) => {
                        let l = open_loops(&o.mesh);
                        let sel_faces =
                            o.selection.domain == super::Domain::Faces && !o.selection.is_empty();
                        if l.len() == 2 {
                            BridgeTarget::Loops(l[0], l[1])
                        } else if sel_faces {
                            BridgeTarget::Faces(
                                o.selection.ids.iter().map(|&f| FaceId::new(f)).collect(),
                            )
                        } else {
                            return Err(CommandError::invalid_with(
                                "loops",
                                format!(
                                    "the object has {} open loops and no face selection; say which two loops to join, or which faces to bridge",
                                    l.len()
                                ),
                                "[vertex on loop A, vertex on loop B], or faces",
                                "give loops: [a, b] with one vertex id on each loop, or faces: two regions to tunnel between",
                            ));
                        }
                    }
                };
                let field = if matches!(target, BridgeTarget::Faces(_)) {
                    "faces"
                } else {
                    "loops"
                };
                self.run_edit(tx, op, idx, |m| {
                    let r = match &target {
                        BridgeTarget::Loops(a, b) => bridge_loops(m, *a, *b, &opts),
                        BridgeTarget::Faces(fs) => bridge_faces(m, fs, &opts),
                    }
                    .map_err(|e| match e {
                        BridgeError::Cuts => CommandError::invalid_with(
                            "cuts",
                            "cuts need two loops with the same vertex count",
                            "0 for loops of different sizes",
                            "drop cuts, or loop_cut the band afterwards",
                        ),
                        BridgeError::SameLoop => {
                            CommandError::invalid("loops", "both vertices are on the same loop")
                        }
                        e @ (BridgeError::Regions(_) | BridgeError::Outline) => {
                            CommandError::invalid_with(
                                "faces",
                                e.to_string(),
                                "two separate face regions, each a patch inside the surface",
                                "select two patches that do not touch each other or an open edge (e.g. a face on each side of a box)",
                            )
                        }
                        BridgeError::Topology => CommandError::invalid_with(
                            field,
                            e.to_string(),
                            "two loops that share no vertex",
                            "pick loops or regions further apart",
                        ),
                        e => failed("bridge", e),
                    })?;
                    Ok(OpOutcome {
                        select_faces: Some(r.faces),
                        ..Default::default()
                    })
                })
            }
            Command::Fill {
                object,
                loops,
                mode,
                beauty,
            } => {
                let idx = self.require(&object)?;
                let o = &self.objects[idx];
                let hs: Vec<HalfEdgeId> = match loops {
                    Some(vs) => {
                        if vs.is_empty() {
                            return Err(CommandError::invalid("loops", "must not be empty"));
                        }
                        vs.iter()
                            .map(|&v| loop_at(&o.mesh, &o.name, "loops", v))
                            .collect::<Result<_, _>>()?
                    }
                    None => open_loops(&o.mesh),
                };
                if hs.is_empty() {
                    let mut res = self.base_result(op, idx);
                    res.warnings
                        .push("fill: the object has no open loops; nothing changed".into());
                    return Ok(res);
                }
                let tri = mode == Some(FillMode::Triangles);
                let fan = mode == Some(FillMode::Fan);
                if tri {
                    let longest = hs.iter().map(|&h| loop_len(&o.mesh, h)).max().unwrap_or(0);
                    if longest > MAX_TRIANGULATED_LOOP {
                        return Err(CommandError::invalid_with(
                            "mode",
                            format!(
                                "triangles: a loop of {longest} vertices is over the limit of {MAX_TRIANGULATED_LOOP}"
                            ),
                            "loops of at most 2048 vertices for mode triangles",
                            "use mode ngon or fan for long loops",
                        ));
                    }
                }
                let beauty = beauty.unwrap_or(true);
                self.run_edit(tx, op, idx, |m| {
                    let r = if fan {
                        fill_fan(m, &hs)
                    } else {
                        fill_holes(m, &hs, tri, tri && beauty)
                    }
                    .map_err(|e| failed("fill", e))?;
                    let mut warnings = Vec::new();
                    if r.unfilled > 0 {
                        warnings.push(format!(
                            "fill: {} loop(s) could not be filled (a loop touching itself, fewer than 3 vertices, a hole outside every outline, a loop crossing or touching an outline in its plane, which leaves that outline and its holes open too, an outline with holes over about 8000 vertices, or too many loops to sort into outlines and holes)",
                            r.unfilled
                        ));
                    }
                    Ok(OpOutcome {
                        select_faces: Some(r.faces),
                        warnings,
                        ..Default::default()
                    })
                })
            }
            Command::GridFill {
                object,
                loop_vertex,
                span,
                offset,
            } => {
                let idx = self.require(&object)?;
                let o = &self.objects[idx];
                let h = match loop_vertex {
                    Some(v) => loop_at(&o.mesh, &o.name, "loop_vertex", v)?,
                    None => {
                        let l = open_loops(&o.mesh);
                        if l.len() != 1 {
                            return Err(CommandError::invalid_with(
                                "loop_vertex",
                                format!("the object has {} open loops; say which to fill", l.len()),
                                "a vertex id on the loop",
                                "give loop_vertex",
                            ));
                        }
                        l[0]
                    }
                };
                let n = loop_len(&o.mesh, h);
                let span = span.map(|s| s as usize);
                if n % 2 == 1 || n < 4 || span.is_some_and(|s| s == 0 || 2 * s >= n) {
                    return Err(CommandError::invalid_with(
                        if span.is_some() { "span" } else { "loop_vertex" },
                        format!("the loop has {n} vertices: grid fill needs an even count of 4 or more and 1 <= span < {}", n / 2),
                        format!("span 1..{}", (n / 2).max(1)),
                        "an odd loop: loop_cut or subdivide one edge first, or use fill",
                    ));
                }
                let offset = offset.unwrap_or(0) as usize % n.max(1);
                self.run_edit(tx, op, idx, |m| {
                    let r = grid_fill(m, h, span, offset).map_err(|e| failed("grid_fill", e))?;
                    Ok(OpOutcome {
                        select_faces: Some(r.faces),
                        ..Default::default()
                    })
                })
            }
            _ => unreachable!("fill_cmd gets bridge, fill or grid_fill"),
        }
    }
}
