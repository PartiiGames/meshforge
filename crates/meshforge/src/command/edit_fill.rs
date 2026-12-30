//! Closing and joining open boundaries: `bridge`, `fill`, `grid_fill`.

use super::edit_ops::{failed, OpOutcome};
use super::types::*;
use super::{select, Saved, Session};
use crate::handles::{FaceId, HalfEdgeId, VertId};
use crate::ops::{
    bridge_chains, bridge_faces, bridge_loops, fill_fan, fill_holes, grid_fill, BridgeError,
    BridgeOptions, MAX_BRIDGE_CUTS, MAX_TRIANGULATED_LOOP,
};

/// What `bridge` joins, resolved before the edit.
enum BridgeTarget {
    Loops(HalfEdgeId, HalfEdgeId),
    Faces(Vec<FaceId>),
    Chains(Vec<HalfEdgeId>, Vec<HalfEdgeId>),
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

/// The boundary half-edges of an open chain through the vertices `vs` in
/// order, in boundary direction: whichever way round is shorter.
pub(super) fn chain_through(
    m: &Mesh,
    name: &str,
    vs: &[u32],
) -> Result<Vec<HalfEdgeId>, CommandError> {
    let bad = |reason: String| {
        CommandError::invalid_with(
            "chains",
            reason,
            "for each chain 2 or more vertices along one open border, in order",
            "give its two ends, or more vertices on the way to choose the side",
        )
    };
    if vs.len() < 2 {
        return Err(bad("a chain needs at least 2 vertices".into()));
    }
    let h0 = loop_at(m, name, "chains", vs[0])?;
    let ring: Vec<HalfEdgeId> = m.loop_halfedges(h0).collect();
    let n = ring.len();
    // Where the border first comes to each vertex.
    let mut first: Vec<(u32, usize)> = (0..n).map(|k| (m.from_vertex(ring[k]).raw(), k)).collect();
    first.sort_unstable();
    first.dedup_by_key(|x| x.0);
    let mut at = Vec::with_capacity(vs.len());
    for &v in vs {
        select::check_vertices(m, name, &[v])?;
        let k = first.binary_search_by_key(&v, |x| x.0).ok();
        at.push(k.map(|k| first[k].1).ok_or_else(|| {
            bad(format!(
                "vertex {v} is not on the open border of vertex {}",
                vs[0]
            ))
        })?);
    }
    // Steps round the ring if every stretch runs forwards / backwards.
    let span = |fwd: bool| -> usize {
        at.windows(2)
            .map(|w| {
                let (a, b) = if fwd { (w[0], w[1]) } else { (w[1], w[0]) };
                (b + n - a) % n
            })
            .map(|d| if d == 0 { n } else { d })
            .sum()
    };
    let (f, b) = (span(true), span(false));
    if f.min(b) >= n {
        return Err(bad(
            "the vertices do not follow each other along the border".into(),
        ));
    }
    let (start, len) = if f <= b {
        (at[0], f)
    } else {
        (at[at.len() - 1], b)
    };
    Ok((0..len).map(|i| ring[(start + i) % n]).collect())
}

/// Length of the loop through boundary half-edge `h`.
pub(crate) fn loop_len(m: &Mesh, h: HalfEdgeId) -> usize {
    m.loop_halfedges(h).count()
}

impl Session {
    #[inline(never)]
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
                chains,
                cuts,
                twist,
                interpolation,
                smoothness,
                profile,
                profile_shape,
                merge,
                merge_at,
            } => {
                let idx = self.require(&object)?;
                if chains.is_some() && (loops.is_some() || faces.is_some()) {
                    return Err(CommandError::invalid_with(
                        "chains",
                        "give one of loops, faces, chains",
                        "one of loops, faces, chains",
                        "chains joins parts of open borders, loops whole ones",
                    ));
                }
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
                if chains.is_some() && twist.is_some() {
                    return Err(CommandError::invalid(
                        "twist",
                        "chains are paired in order; twist turns whole loops only",
                    ));
                }
                let number = |field: &str, v: Option<f32>, d: f32, lo: f32, hi: f32| {
                    let x = v.unwrap_or(d);
                    if x.is_finite() && (lo..=hi).contains(&x) {
                        return Ok(x);
                    }
                    Err(CommandError::invalid_with(
                        field,
                        format!("must be in {lo}..={hi}, got {x}"),
                        format!("{lo}..={hi}"),
                        "",
                    ))
                };
                let smoothness = number("smoothness", smoothness, 1.0, 0.0, 100.0)?;
                let profile = number("profile", profile, 0.0, -100.0, 100.0)?;
                if merge_at.is_some() && !merge {
                    return Err(CommandError::invalid_with(
                        "merge_at",
                        "only applies with merge",
                        "merge: true",
                        "",
                    ));
                }
                let merge_at = number("merge_at", merge_at, 0.5, 0.0, 1.0)?;
                if merge && cuts > 0 {
                    return Err(CommandError::invalid(
                        "cuts",
                        "merge welds the loops; there is no band to cut",
                    ));
                }
                let mut notes = Vec::new();
                if cuts == 0 && !merge {
                    if interpolation.is_some_and(|i| i != BridgeInterpolation::Linear) {
                        notes.push("bridge: interpolation shapes the cut rings; with cuts 0 there are none".to_string());
                    }
                    if profile != 0.0 {
                        notes.push(
                            "bridge: profile shapes the cut rings; with cuts 0 there are none"
                                .to_string(),
                        );
                    }
                }
                let opts = BridgeOptions {
                    cuts,
                    twist: twist.unwrap_or(0),
                    curve: interpolation.unwrap_or_default().into(),
                    smoothness,
                    profile,
                    profile_shape: profile_shape.unwrap_or_default().into(),
                    merge: merge.then_some(merge_at),
                };
                let o = &self.objects[idx];
                if let Some([a, b]) = &chains {
                    let target = BridgeTarget::Chains(
                        chain_through(&o.mesh, &o.name, a)?,
                        chain_through(&o.mesh, &o.name, b)?,
                    );
                    return self.run_bridge(tx, op, idx, &target, &opts, notes);
                }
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
                self.run_bridge(tx, op, idx, &target, &opts, notes)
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

    fn run_bridge(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        idx: usize,
        target: &BridgeTarget,
        opts: &BridgeOptions,
        notes: Vec<String>,
    ) -> Result<CommandResult, CommandError> {
        let field = match target {
            BridgeTarget::Faces(_) => "faces",
            BridgeTarget::Loops(..) => "loops",
            BridgeTarget::Chains(..) => "chains",
        };
        self.run_edit(tx, op, idx, |m| {
            let r = match target {
                BridgeTarget::Loops(a, b) => bridge_loops(m, *a, *b, opts),
                BridgeTarget::Faces(fs) => bridge_faces(m, fs, opts),
                BridgeTarget::Chains(a, b) => bridge_chains(m, a, b, opts),
            }
            .map_err(|e| match e {
                BridgeError::MergeCounts(..) => CommandError::invalid_with(
                    "merge",
                    e.to_string(),
                    "two loops with the same vertex count",
                    "bridge without merge joins loops of different sizes",
                ),
                BridgeError::SameLoop => {
                    CommandError::invalid("loops", "both vertices are on the same loop")
                }
                BridgeError::Chain => CommandError::invalid_with(
                    "chains",
                    "covers its whole border loop",
                    "a part of a border loop",
                    "use loops to join whole loops",
                ),
                e @ (BridgeError::Regions(_) | BridgeError::Outline) => CommandError::invalid_with(
                    "faces",
                    e.to_string(),
                    "two separate face regions, each a patch inside the surface",
                    "select two patches that do not touch each other or an open edge (e.g. a face on each side of a box)",
                ),
                BridgeError::Topology => CommandError::invalid_with(
                    field,
                    e.to_string(),
                    "two loops that share no vertex",
                    "pick loops or regions further apart",
                ),
                e => failed("bridge", e),
            })?;
            Ok(OpOutcome {
                select_faces: (r.merged == 0).then_some(r.faces),
                warnings: notes,
                ..Default::default()
            })
        })
    }
}
