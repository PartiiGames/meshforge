//! ===================================================================
//! OPS INTEGRATION POINT: the only file to touch when the edit ops land.
//! ===================================================================
//!
//! The command layer ([`super::Session`]) has already
//!
//! * resolved the object and checked every id (faces/vertices alive, the
//!   loop-cut edge exists) and the numeric arguments,
//! * taken an undo snapshot. If a function here returns `Err` (or leaves an
//!   invalid mesh in debug builds), the mesh is rolled back, so an op may bail
//!   out halfway,
//! * arranged to diff element slots afterwards. New and deleted face/vertex
//!   ids are reported to the agent automatically, provided the op appends new
//!   elements and tombstones deleted ones (the core's rules). An op that
//!   renumbers (calls `Mesh::compact`) must return the `Remap` in
//!   [`OpOutcome::remap`].
//!
//! Each function below calls into `crate::ops` (they started as stubs returning [`CommandError::NotImplemented`]).
//! To wire an op, replace its body with a call into `crate::ops`, e.g.
//!
//! ```ignore
//! pub(crate) fn extrude(mesh: &mut Mesh, faces: &[FaceId], distance: f32) -> OpResult {
//!     let top = crate::ops::extrude_faces(mesh, faces, distance).map_err(|e| failed("extrude", e))?;
//!     Ok(OpOutcome { select_faces: Some(top), ..Default::default() })
//! }
//! ```
//!
//! and update the matching `docs/command-api.md` entry if the semantics differ.

#[cfg(feature = "boolean")]
use super::types::BooleanMode;
use super::types::{Axis, CommandError};
use crate::mesh::{Mesh, Remap};
use crate::{FaceId, HalfEdgeId, VertId};

/// What an op reports back beyond the slot diff.
#[derive(Debug, Default)]
pub(crate) struct OpOutcome {
    /// Faces to select afterwards (e.g. the extruded caps, so the agent can
    /// `transform` them next). `None` keeps the previous selection (minus
    /// deleted ids).
    pub select_faces: Option<Vec<FaceId>>,
    /// Set if the op renumbered elements.
    pub remap: Option<Remap>,
    /// Non-fatal notes passed through to the result.
    pub warnings: Vec<String>,
    /// Keep the stored normals the op wrote (e.g. bevel's harden normals)
    /// instead of dropping them.
    pub keep_normals: bool,
    /// `uv_unwrap` statistics.
    pub uv: Option<super::types::UvInfo>,
    /// `bevel` of edges: edges bevelled.
    pub edges: Option<usize>,
    /// `tidy` statistics.
    pub tidy: Option<super::types::TidyInfo>,
}

pub(crate) type OpResult = Result<OpOutcome, CommandError>;

/// Maps a kernel error into a structured command error.
pub(crate) fn failed(op: &str, e: impl std::fmt::Display) -> CommandError {
    CommandError::OpFailed {
        op: op.into(),
        reason: e.to_string(),
    }
}

/// Region-extrude `faces` (non-empty, alive) by `distance` along their normals.
/// Selects the extruded caps.
pub(crate) fn extrude(mesh: &mut Mesh, faces: &[FaceId], distance: f32) -> OpResult {
    let r = crate::ops::extrude_faces(mesh, faces, distance).map_err(|e| failed("extrude", e))?;
    Ok(OpOutcome {
        select_faces: Some(r.top_faces),
        ..Default::default()
    })
}

/// Catmull-Clark subdivide the whole mesh `levels` (1..=4) times. Renumbers
/// everything: vertices map to their vertex points, each old face to its
/// first child face (a face selection keeps one child per selected face).
pub(crate) fn subdivide(mesh: &mut Mesh, levels: u32) -> OpResult {
    let nf_old = mesh.face_slots();
    let r = crate::ops::subdivide_catmull_clark(mesh, levels);
    let mut faces = vec![u32::MAX; nf_old];
    for (new, old) in r.face_origin.iter().enumerate().rev() {
        faces[old.index()] = new as u32;
    }
    let remap = Remap {
        vertices: r
            .vertex_map
            .iter()
            .map(|v| v.map_or(u32::MAX, |v| v.raw()))
            .collect(),
        halfedges: Vec::new(),
        faces,
    };
    Ok(OpOutcome {
        remap: Some(remap),
        ..Default::default()
    })
}

/// Mirror across the plane `axis = 0` and weld on-plane vertices within
/// `merge_distance` (>= 0).
pub(crate) fn mirror(mesh: &mut Mesh, axis: Axis, merge_distance: f32) -> OpResult {
    let axis = match axis {
        Axis::X => crate::ops::Axis::X,
        Axis::Y => crate::ops::Axis::Y,
        Axis::Z => crate::ops::Axis::Z,
    };
    crate::ops::mirror(mesh, &crate::ops::MirrorOptions::new(axis, merge_distance));
    Ok(OpOutcome::default())
}

/// Weld vertices closer than `distance` (> 0). `vertices`: restrict to these
/// (alive) vertices; `None` = all. Renumbers if anything welded.
pub(crate) fn merge_by_distance(
    mesh: &mut Mesh,
    distance: f32,
    vertices: Option<&[VertId]>,
) -> OpResult {
    let r = crate::ops::merge_vertices_by_distance(mesh, distance, vertices);
    if r.merged_vertices == 0 {
        return Ok(OpOutcome {
            warnings: vec![format!(
                "merge_by_distance: no vertices were closer than {distance}; nothing merged"
            )],
            ..Default::default()
        });
    }
    let id = |x: Option<u32>| x.unwrap_or(u32::MAX);
    let remap = Remap {
        vertices: r
            .vertex_map
            .iter()
            .map(|v| id(v.map(|v| v.raw())))
            .collect(),
        halfedges: Vec::new(),
        faces: r.face_map.iter().map(|f| id(f.map(|f| f.raw()))).collect(),
    };
    let mut warnings = Vec::new();
    if r.removed_faces > 0 {
        warnings.push(format!("{} collapsed faces removed", r.removed_faces));
    }
    Ok(OpOutcome {
        remap: Some(remap),
        warnings,
        ..Default::default()
    })
}

/// Insert `cuts` (>= 1) edge loops across the quad ring through the edge of
/// half-edge `edge` (alive), evenly spaced.
pub(crate) fn loop_cut(mesh: &mut Mesh, edge: HalfEdgeId, cuts: u32) -> OpResult {
    crate::ops::loop_cut(mesh, edge.edge(), cuts, 0.5).map_err(|e| failed("loop_cut", e))?;
    Ok(OpOutcome::default())
}

/// What `bevel` acts on, resolved by the session.
#[derive(Debug)]
pub(crate) enum BevelTarget {
    /// Edges (boundary edges among them are skipped with a warning).
    Edges(Vec<crate::EdgeId>),
    /// Vertices to cut off.
    Vertices(Vec<VertId>),
}

/// A resolved bevel target plus notes about how it was resolved.
#[derive(Debug)]
pub(crate) struct BevelTargetSpec {
    pub kind: BevelTarget,
    pub warnings: Vec<String>,
}

/// Bevel (non-empty target, checked arguments). Selects the new faces;
/// renumbers only when the mesh had tombstones.
pub(crate) fn bevel(
    mesh: &mut Mesh,
    target: &BevelTarget,
    width: f32,
    segments: u32,
    profile: f32,
    opts: &crate::ops::BevelOptions,
) -> OpResult {
    let run = |m: &mut Mesh, o: &crate::ops::BevelOptions| match target {
        BevelTarget::Edges(e) => crate::ops::bevel_edges(m, e, width, segments, profile, o),
        BevelTarget::Vertices(v) => crate::ops::bevel_vertices(m, v, width, segments, profile, o),
    };
    // Unclamped: find (on a copy) the scale clamping would have used, to
    // warn when the bevels overlap.
    let fit = if opts.clamp_overlap {
        1.0
    } else {
        let mut copy = mesh.clone();
        let o = crate::ops::BevelOptions {
            clamp_overlap: true,
            ..*opts
        };
        run(&mut copy, &o).map_or(1.0, |r| r.clamp_factor)
    };
    let r = run(mesh, opts).map_err(|e| failed("bevel", e))?;
    let mut warnings = Vec::new();
    if fit < 1.0 {
        warnings.push(format!(
            "clamp is false and the width is {:.0}% of what fits: the bevels overlap, so the mesh crosses itself (query validate reports self_intersections); use clamp: true, or width <= {:.4}",
            100.0 / fit,
            width * fit
        ));
    }
    if r.skipped_edges > 0 {
        warnings.push(format!(
            "{} open boundary edge(s) cannot be bevelled and were skipped",
            r.skipped_edges
        ));
    }
    warnings.extend(crate::ops::bevel::clamp_warning(&r));
    Ok(OpOutcome {
        edges: matches!(target, BevelTarget::Edges(_)).then_some(r.bevelled_edges),
        select_faces: Some(r.new_faces),
        remap: r.remap,
        warnings,
        keep_normals: opts.harden_normals,
        ..Default::default()
    })
}

/// Array (count >= 2, checked options). Selects the new copies' faces.
pub(crate) fn array(mesh: &mut Mesh, opts: &crate::modifiers::ArrayOptions) -> OpResult {
    let r = crate::modifiers::array(mesh, opts).map_err(|e| failed("array", e))?;
    let mut warnings = Vec::new();
    if r.merged > 0 {
        warnings.push(format!("{} vertices welded between copies", r.merged));
    }
    // Welding renumbers; report it so the caller re-queries ids.
    let remap = match (r.remap, r.merged > 0) {
        (Some(rm), _) => Some(rm),
        (None, true) => Some(Remap {
            vertices: Vec::new(),
            halfedges: Vec::new(),
            faces: Vec::new(),
        }),
        (None, false) => None,
    };
    Ok(OpOutcome {
        select_faces: if remap.is_none() {
            Some(r.new_faces)
        } else {
            None
        },
        remap,
        warnings,
        ..Default::default()
    })
}

/// Solidify (thickness > 0, checked options). Selects the inner shell.
pub(crate) fn solidify(mesh: &mut Mesh, opts: &crate::modifiers::SolidifyOptions) -> OpResult {
    let r = crate::modifiers::solidify(mesh, opts).map_err(|e| failed("solidify", e))?;
    Ok(OpOutcome {
        // Shell ids index the result, also when the input had deleted faces
        // and was compacted first (then the old selection is remapped and
        // replaced by this one).
        select_faces: Some(r.shell_faces),
        remap: r.remap,
        ..Default::default()
    })
}

/// UV-unwrap the whole mesh (options already validated by the caller).
#[cfg(feature = "uv")]
///
/// `generated`: the layer holds a primitive's default UVs, so replacing it
/// is expected and does not warn.
pub(crate) fn uv_unwrap(
    mesh: &mut Mesh,
    opts: &crate::uv::UnwrapOptions,
    generated: bool,
) -> OpResult {
    let had_layer = mesh
        .attr(crate::attr::AttrDomain::Corner, &opts.layer)
        .is_some();
    let kept = if had_layer && opts.keep_existing_seams {
        crate::uv::seams_from_layer(mesh, &opts.layer).len()
    } else {
        0
    };
    let r = crate::uv::unwrap(mesh, opts).map_err(|e| failed("uv_unwrap", e))?;
    let m = crate::uv::measure(mesh, &opts.layer).unwrap_or_default();
    let mut warnings = r.warnings;
    if had_layer && !generated {
        warnings.push(if opts.keep_existing_seams {
            format!(
                "'{}' already had UVs: kept its {kept} seam edges and replaced the coordinates",
                opts.layer
            )
        } else {
            format!(
                "'{}' already had UVs: replaced them (pass keep_seams to keep its seams)",
                opts.layer
            )
        });
    }
    if opts.charts == crate::uv::ChartMode::Seams && r.charts == 1 && mesh.num_faces() > 1 {
        warnings.push(
            "method seams produced a single chart: the seams do not cut the mesh into pieces; \
             add seams or use method auto"
                .into(),
        );
    }
    Ok(OpOutcome {
        warnings,
        uv: Some(super::types::UvInfo {
            layer: opts.layer.clone(),
            charts: r.charts,
            seam_edges: r.seam_edges,
            flipped: m.flipped,
            pack_efficiency: m.pack_efficiency,
            l2_stretch: m.l2_stretch,
            max_stretch: m.max_stretch,
            angle_distortion_deg: m.angle_distortion_deg,
        }),
        ..Default::default()
    })
}

/// Replaces `mesh` by `mesh <mode> other` (both closed). Renumbers everything:
/// no old id survives, so the selection is cleared. `max_faces` is a strict
/// output bound checked before re-triangulating.
#[cfg(feature = "boolean")]
pub(crate) fn boolean(
    mesh: &mut Mesh,
    other: &Mesh,
    mode: BooleanMode,
    max_faces: usize,
    tidy: bool,
) -> OpResult {
    let op = match mode {
        BooleanMode::Union => crate::ops::BooleanOp::Union,
        BooleanMode::Difference => crate::ops::BooleanOp::Difference,
        BooleanMode::Intersection => crate::ops::BooleanOp::Intersection,
    };
    let opts = crate::ops::BooleanOptions {
        max_faces: Some(max_faces),
        tidy,
        ..Default::default()
    };
    let r = crate::ops::boolean_with_report(mesh, other, op, &opts).map_err(|e| match e {
        crate::ops::BooleanError::NotClosed {
            operand,
            boundary_edges,
        } => {
            let field = match operand {
                crate::ops::BooleanOperand::A => "object",
                crate::ops::BooleanOperand::B => "with",
            };
            CommandError::invalid_with(
                field,
                format!(
                    "the {field} mesh is open ({boundary_edges} boundary edges); booleans need closed (watertight) meshes"
                ),
                "a closed mesh (query validate: no boundary edges)",
                "close it first: merge_by_distance welds cracks between coincident vertices; solidify gives a sheet thickness; or rebuild the part from closed primitives",
            )
        }
        e => failed("boolean", e),
    })?;
    let remap = Remap {
        vertices: vec![u32::MAX; mesh.vertex_slots()],
        halfedges: Vec::new(),
        faces: vec![u32::MAX; mesh.face_slots()],
    };
    *mesh = r.mesh;
    Ok(OpOutcome {
        remap: Some(remap),
        warnings: r.warnings,
        ..Default::default()
    })
}

/// Merge coplanar faces into convex polygons and dissolve collinear
/// vertices (`angle_deg` checked by the caller). Renumbers if anything
/// changed: each old face maps to the polygon it joined.
pub(crate) fn tidy(mesh: &mut Mesh, angle_deg: f32) -> OpResult {
    let r = crate::ops::tidy(
        mesh,
        &crate::ops::TidyOptions {
            angle_deg,
            ..Default::default()
        },
    );
    let info = super::types::TidyInfo {
        faces: [r.faces_before, r.faces_after],
        tris: [r.triangles_before, r.triangles_after],
        vertices_removed: r.removed_vertices,
    };
    if !r.changed {
        return Ok(OpOutcome {
            warnings: vec![format!(
                "tidy: no coplanar faces to merge within {angle_deg} degrees (faces differ in material, tags or UV chart, or would not form convex polygons); nothing changed"
            )],
            tidy: Some(info),
            ..Default::default()
        });
    }
    let id = |x: Option<u32>| x.unwrap_or(u32::MAX);
    let remap = Remap {
        vertices: r
            .vertex_map
            .iter()
            .map(|v| id(v.map(|v| v.raw())))
            .collect(),
        halfedges: Vec::new(),
        faces: r.face_map.iter().map(|f| id(f.map(|f| f.raw()))).collect(),
    };
    Ok(OpOutcome {
        remap: Some(remap),
        tidy: Some(info),
        ..Default::default()
    })
}

/// Decimate to `target` (checked by the caller). Rebuilds the mesh: returns
/// the vertex/face remap (a surviving vertex keeps its identity; each old
/// face maps to the first triangle derived from it).
#[cfg(feature = "decimate")]
pub(crate) fn decimate(
    mesh: &mut Mesh,
    target: crate::ops::DecimateTarget,
    opts: &crate::ops::DecimateOptions,
) -> OpResult {
    let r = crate::ops::decimate(mesh, target, opts).map_err(|e| failed("decimate", e))?;
    let id = |x: Option<u32>| x.unwrap_or(u32::MAX);
    let remap = Remap {
        vertices: r
            .vertex_map
            .iter()
            .map(|v| id(v.map(|v| v.raw())))
            .collect(),
        halfedges: Vec::new(),
        faces: r.face_map.iter().map(|f| id(f.map(|f| f.raw()))).collect(),
    };
    let mut warnings = Vec::new();
    if r.target_triangles >= r.triangles_before {
        warnings.push(format!(
            "target {} is at or above the current {} triangles: nothing to decimate \
             (the mesh was only triangulated)",
            r.target_triangles, r.triangles_before
        ));
    } else if !r.reached_target {
        warnings.push(format!(
            "stopped at {} triangles (target {}): no further collapse is legal \
             (locks, seams, boundaries or topology)",
            r.triangles_after, r.target_triangles
        ));
    }
    Ok(OpOutcome {
        remap: Some(remap),
        warnings,
        ..Default::default()
    })
}
