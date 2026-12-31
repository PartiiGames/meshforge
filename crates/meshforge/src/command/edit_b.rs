//! Wave-2 edit commands: `smooth`, `separate`, `triangulate`,
//! `tris_to_quads`, `symmetrize`, `convex_hull`, `spin` and `screw`.

use super::edit_ops::{failed, OpOutcome};
use super::types::*;
use super::{
    finite3, has_normals, in_coord_range, select, strip_normals, Saved, Session, SessionObject,
    COORD_HINT,
};
use crate::handles::{FaceId, VertId};
use crate::mesh::{Mesh, Remap};
use crate::ops::{
    convex_hull_mesh_vertices, smooth_vertices, spin, split_by_material, split_loose,
    split_parts, symmetrize, tris_to_quads, triangulate_faces, triangulate_work, HullError, NgonMethod,
    QuadMethod, SmoothOptions, SpinOptions, SymmetrizeOptions, TrisToQuadsOptions,
    MAX_SMOOTH_REPEAT, MAX_SPIN_STEPS,
};

/// Most objects one `separate` may create (`budget_exceeded` with
/// `limit_kind` `objects` above it).
pub const MAX_SEPARATE_OBJECTS: u64 = 10_000;

/// Most corner work one `triangulate` may do ([`crate::ops::triangulate_work`]
/// summed over the chosen faces: corners for fans, 4 x corners squared
/// for faces that are clipped, plus corners squared for `beauty` flips up
/// to [`crate::ops::MAX_FLIP_CORNERS`] corners). About one 8000-corner
/// non-convex n-gon; `budget_exceeded` with `limit_kind` `triangulate_work`
/// above it.
pub const MAX_TRIANGULATE_WORK: u64 = 1 << 28;

impl Session {
    /// The work checks of `separate` (objects it would create) and
    /// `triangulate` (corner work on big n-gons), before anything runs.
    /// Bad arguments pass here; the command reports them.
    pub(super) fn check_edit_b_work(&self, cmd: &Command) -> Result<(), CommandError> {
        match cmd {
            Command::Separate { object, by, .. } => {
                let Some(o) = self.object(object) else {
                    return Ok(());
                };
                let m = &o.mesh;
                let parts = match by.unwrap_or_default() {
                    SeparateMode::Selected => return Ok(()),
                    SeparateMode::Loose => m.shell_ids().1 as u64,
                    SeparateMode::Material => {
                        let mats = m
                            .attr(crate::attr::AttrDomain::Face, crate::attr::MATERIAL)
                            .and_then(|d| d.as_i32());
                        let mut keys: Vec<i32> =
                            m.faces().map(|f| mats.map_or(-1, |v| v[f.index()])).collect();
                        keys.sort_unstable();
                        keys.dedup();
                        keys.len() as u64
                    }
                };
                // The first part stays in the object.
                let new = parts.saturating_sub(1);
                if new <= MAX_SEPARATE_OBJECTS {
                    return Ok(());
                }
                Err(CommandError::BudgetExceeded {
                    op: cmd.op_name().into(),
                    estimated_faces: new,
                    limit: MAX_SEPARATE_OBJECTS,
                    limit_kind: Some("objects".into()),
                    field: Some("by".into()),
                    hint: format!(
                        "'{object}' would split into {parts} parts; select fewer faces and use by: selected, or merge_by_distance / join parts first"
                    ),
                })
            }
            Command::Triangulate {
                object,
                faces,
                ngon_method,
                ..
            } => {
                let Some(o) = self.object(object) else {
                    return Ok(());
                };
                let m = &o.mesh;
                let ngon = match ngon_method.unwrap_or_default() {
                    NgonMethodArg::Beauty => NgonMethod::Beauty,
                    NgonMethodArg::Clip => NgonMethod::Clip,
                };
                let work_of = |f: FaceId| triangulate_work(m, f, ngon);
                let work: u64 = match self.predict_faces_arg(object, faces) {
                    Some(ids) => {
                        let mut ids = ids;
                        ids.sort_unstable();
                        ids.dedup();
                        ids.into_iter()
                            .map(FaceId::new)
                            .filter(|&f| f.index() < m.face_slots() && m.is_face_alive(f))
                            .map(work_of)
                            .fold(0u64, u64::saturating_add)
                    }
                    None => m.faces().map(work_of).fold(0u64, u64::saturating_add),
                };
                if work <= MAX_TRIANGULATE_WORK {
                    return Ok(());
                }
                Err(CommandError::BudgetExceeded {
                    op: cmd.op_name().into(),
                    estimated_faces: work,
                    limit: MAX_TRIANGULATE_WORK,
                    limit_kind: Some("triangulate_work".into()),
                    field: Some("faces".into()),
                    hint: "a non-convex face has too many corners to clip in one call; split it first (bisect, once or more), or decimate".into(),
                })
            }
            _ => Ok(()),
        }
    }
}

/// A [`Remap`] from per-slot vertex and face maps.
fn remap_of(vertices: &[Option<VertId>], faces: &[Option<FaceId>]) -> Remap {
    Remap {
        vertices: vertices
            .iter()
            .map(|v| v.map_or(u32::MAX, |v| v.raw()))
            .collect(),
        halfedges: Vec::new(),
        faces: faces.iter().map(|f| f.map_or(u32::MAX, |f| f.raw())).collect(),
    }
}

fn angle_deg(field: &str, v: Option<f32>, default: f32) -> Result<f32, CommandError> {
    let x = v.unwrap_or(default);
    if !(x.is_finite() && (0.0..=180.0).contains(&x)) {
        return Err(CommandError::invalid_with(
            field,
            format!("must be in 0..=180 degrees, got {x}"),
            "0..=180",
            "40 is Blender's default",
        ));
    }
    Ok(x)
}

fn axis_vec(v: Option<[f32; 3]>) -> Result<[f32; 3], CommandError> {
    let a = finite3("axis", v.unwrap_or([0.0, 1.0, 0.0]))?;
    if a.iter().all(|&x| x == 0.0) {
        return Err(CommandError::invalid_with(
            "axis",
            "must not be [0, 0, 0]",
            "a non-zero direction",
            "[0, 1, 0] turns around Y (up)",
        ));
    }
    Ok(a)
}

fn parse_axes(a: Option<&str>) -> Result<[bool; 3], CommandError> {
    let Some(s) = a else {
        return Ok([true; 3]);
    };
    let mut out = [false; 3];
    for c in s.chars() {
        match c.to_ascii_lowercase() {
            'x' => out[0] = true,
            'y' => out[1] = true,
            'z' => out[2] = true,
            _ => {
                return Err(CommandError::invalid_with(
                    "axes",
                    format!("must be letters from \"xyz\", got {s:?}"),
                    "\"xyz\", \"xy\", \"z\", ...",
                    "\"xz\" smooths within the floor plane and keeps heights (Y is up)",
                ))
            }
        }
    }
    if out == [false; 3] {
        return Err(CommandError::invalid("axes", "must name at least one axis"));
    }
    Ok(out)
}

impl Session {
    /// Vertices an edit acts on: `vertices`, the vertices of `faces`, else
    /// the selection's; `None` = all.
    fn eb_vertices(
        &self,
        idx: usize,
        vertices: Option<Vec<u32>>,
        faces: Option<Vec<u32>>,
    ) -> Result<Option<Vec<VertId>>, CommandError> {
        let o = &self.objects[idx];
        let ids = match (faces, vertices) {
            (Some(_), Some(_)) => {
                return Err(CommandError::invalid(
                    "faces",
                    "give faces or vertices, not both",
                ))
            }
            (Some(f), None) => {
                if f.is_empty() {
                    return Err(CommandError::invalid("faces", "must not be empty"));
                }
                select::check_faces(&o.mesh, &o.name, &f)?;
                select::face_vertices(&o.mesh, &f)
            }
            (None, Some(v)) => {
                if v.is_empty() {
                    return Err(CommandError::invalid("vertices", "must not be empty"));
                }
                select::check_vertices(&o.mesh, &o.name, &v)?;
                v
            }
            (None, None) if !o.selection.is_empty() => o.selection.vertex_ids(&o.mesh),
            (None, None) => return Ok(None),
        };
        Ok(Some(ids.into_iter().map(VertId::new).collect()))
    }

    /// Faces an edit acts on: explicit (checked), else the face selection,
    /// else every face.
    fn eb_faces(&self, idx: usize, faces: Option<Vec<u32>>) -> Result<Vec<u32>, CommandError> {
        let o = &self.objects[idx];
        match faces {
            Some(_) => self.resolve_faces(idx, faces),
            None if o.selection.domain == Domain::Faces && !o.selection.is_empty() => {
                Ok(o.selection.ids.clone())
            }
            None => Ok(o.mesh.faces().map(|f| f.raw()).collect()),
        }
    }

    /// Saves what a position-only edit changes (the whole object if it
    /// stores normals, which the edit drops).
    fn eb_save_moving(&self, tx: &mut Vec<Saved>, idx: usize) {
        if has_normals(&self.objects[idx].mesh) {
            let name = self.objects[idx].name.clone();
            self.save_object(tx, &name);
        } else {
            self.save_positions(tx, idx);
        }
    }

    #[inline(never)]
    pub(super) fn edit_b_cmd(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        match cmd {
            Command::Smooth {
                object,
                vertices,
                faces,
                factor,
                repeat,
                axes,
                preserve_volume,
                pin_boundary,
                taubin,
            } => {
                let idx = self.require(&object)?;
                let factor = factor.unwrap_or(0.5);
                if !(factor.is_finite() && (0.0..=1.0).contains(&factor)) {
                    return Err(CommandError::invalid_with(
                        "factor",
                        format!("must be in 0..=1, got {factor}"),
                        "0..=1",
                        "0.5 moves each vertex half way to its neighbours' mean per pass",
                    ));
                }
                let repeat = repeat.unwrap_or(1);
                if !(1..=MAX_SMOOTH_REPEAT).contains(&repeat) {
                    return Err(CommandError::invalid_with(
                        "repeat",
                        format!("must be in 1..={MAX_SMOOTH_REPEAT}, got {repeat}"),
                        format!("1..={MAX_SMOOTH_REPEAT}"),
                        "5 to 20 passes smooth noise; more flattens detail",
                    ));
                }
                let axes = parse_axes(axes.as_deref())?;
                let ids = self.eb_vertices(idx, vertices, faces)?;
                self.eb_save_moving(tx, idx);
                let mesh = &mut self.obj_mut(idx).mesh;
                let r = smooth_vertices(
                    mesh,
                    ids.as_deref(),
                    &SmoothOptions {
                        factor,
                        repeat,
                        axes,
                        preserve_volume,
                        pin_boundary,
                        taubin,
                    },
                );
                strip_normals(mesh);
                let mut res = self.base_result(op, idx);
                res.moved_vertices = Some(r.moved);
                res.changed_objects = vec![object];
                if r.moved == 0 {
                    res.warnings.push(
                        "smooth: nothing moved (no chosen vertex has a neighbour, or all are pinned)"
                            .into(),
                    );
                }
                if r.volume_unkept > 0 {
                    res.warnings.push(format!(
                        "smooth: the volume could not be restored on {} of {repeat} passes (the moved part holds too little of it); volume {:.6} -> {:.6}",
                        r.volume_unkept, r.volume_before, r.volume_after
                    ));
                }
                Ok(res)
            }
            Command::Separate {
                object,
                by,
                faces,
                name,
            } => self.separate(tx, op, object, by.unwrap_or_default(), faces, name),
            Command::Triangulate {
                object,
                faces,
                quad_method,
                ngon_method,
            } => {
                let idx = self.require(&object)?;
                let all = faces.is_none()
                    && !(self.objects[idx].selection.domain == Domain::Faces
                        && !self.objects[idx].selection.is_empty());
                let fs: Vec<FaceId> = self
                    .eb_faces(idx, faces)?
                    .into_iter()
                    .map(FaceId::new)
                    .collect();
                let quad = match quad_method.unwrap_or_default() {
                    QuadMethodArg::Beauty => QuadMethod::Beauty,
                    QuadMethodArg::Fixed => QuadMethod::Fixed,
                    QuadMethodArg::FixedAlternate => QuadMethod::FixedAlternate,
                    QuadMethodArg::ShortestDiagonal => QuadMethod::ShortestDiagonal,
                    QuadMethodArg::LongestDiagonal => QuadMethod::LongestDiagonal,
                };
                let ngon = match ngon_method.unwrap_or_default() {
                    NgonMethodArg::Beauty => NgonMethod::Beauty,
                    NgonMethodArg::Clip => NgonMethod::Clip,
                };
                let m = &self.objects[idx].mesh;
                if fs.iter().all(|&f| m.face_degree(f) <= 3) {
                    let mut res = self.base_result(op, idx);
                    res.warnings
                        .push("triangulate: every chosen face is already a triangle; nothing changed".into());
                    return Ok(res);
                }
                self.run_edit(tx, op, idx, |m| {
                    let r = triangulate_faces(m, Some(&fs), quad, ngon);
                    Ok(OpOutcome {
                        remap: Some(remap_of(&r.vertex_map, &r.face_map)),
                        select_faces: (!all).then_some(r.new_faces),
                        warnings: (r.folded > 0)
                            .then(|| {
                                format!(
                                    "triangulate: {} faces have triangles that lie folded over others: their outline crosses itself, or touches itself and has too many corners to split it right, or they are bent that far; undo and split them first (bisect), or booleans may leave holes there",
                                    r.folded
                                )
                            })
                            .into_iter()
                            .collect(),
                        ..Default::default()
                    })
                })
            }
            Command::TrisToQuads {
                object,
                faces,
                face_threshold_deg,
                shape_threshold_deg,
                uvs,
                seams,
                sharp,
                materials,
                colors,
            } => {
                let idx = self.require(&object)?;
                let opts = TrisToQuadsOptions {
                    face_threshold_deg: angle_deg("face_threshold_deg", face_threshold_deg, 40.0)?,
                    shape_threshold_deg: angle_deg(
                        "shape_threshold_deg",
                        shape_threshold_deg,
                        40.0,
                    )?,
                    respect_uvs: uvs.unwrap_or(false),
                    respect_seams: seams.unwrap_or(true),
                    respect_sharp: sharp.unwrap_or(true),
                    respect_materials: materials.unwrap_or(true),
                    respect_colors: colors.unwrap_or(false),
                };
                let fs: Vec<FaceId> = self
                    .eb_faces(idx, faces)?
                    .into_iter()
                    .map(FaceId::new)
                    .collect();
                let mut joined = 0;
                let mut res = self.run_edit(tx, op, idx, |m| {
                    let r = tris_to_quads(m, Some(&fs), &opts);
                    joined = r.joined;
                    Ok(OpOutcome {
                        remap: Some(remap_of(&r.vertex_map, &r.face_map)),
                        ..Default::default()
                    })
                })?;
                if joined == 0 {
                    res.warnings.push(
                        "tris_to_quads: no triangle pair met the thresholds (or seams, materials, UVs or sharp edges kept them apart); nothing joined"
                            .into(),
                    );
                }
                Ok(res)
            }
            Command::Symmetrize {
                object,
                axis,
                keep,
                offset,
                merge_distance,
            } => {
                let idx = self.require(&object)?;
                let origin = offset.unwrap_or(0.0);
                if !(origin.is_finite() && in_coord_range(origin)) {
                    return Err(CommandError::invalid_with(
                        "offset",
                        format!("must be finite and within ±1e9, got {origin}"),
                        "-1e9..=1e9",
                        COORD_HINT,
                    ));
                }
                let md = merge_distance.unwrap_or(1e-4);
                if !(md.is_finite() && md >= 0.0 && in_coord_range(md)) {
                    return Err(CommandError::invalid_with(
                        "merge_distance",
                        format!("must be >= 0, got {md}"),
                        ">= 0",
                        "1e-4 welds vertices on the plane",
                    ));
                }
                let keep = keep.unwrap_or_default();
                let opts = SymmetrizeOptions {
                    axis: match axis.unwrap_or(Axis::X) {
                        Axis::X => crate::ops::Axis::X,
                        Axis::Y => crate::ops::Axis::Y,
                        Axis::Z => crate::ops::Axis::Z,
                    },
                    keep_positive: keep == SymmetrizeKeep::Positive,
                    origin,
                    merge_distance: md,
                };
                self.run_edit(tx, op, idx, |m| {
                    let r = symmetrize(m, &opts);
                    if m.num_faces() == 0 {
                        return Err(CommandError::invalid_with(
                            "keep",
                            "no face reaches into the kept half, so nothing would be left",
                            "the side the geometry is on",
                            match keep {
                                SymmetrizeKeep::Negative => "use keep: positive, or move the plane with offset",
                                SymmetrizeKeep::Positive => "use keep: negative, or move the plane with offset",
                            },
                        ));
                    }
                    let mut warnings = Vec::new();
                    if r.multi_crossing_faces > 0 {
                        warnings.push(format!(
                            "symmetrize: {} non-convex face(s) cross the plane more than twice; their kept parts touch the plane in several places and the weld pinches them (triangulate them first for a clean cut)",
                            r.multi_crossing_faces
                        ));
                    }
                    Ok(OpOutcome {
                        remap: Some(remap_of(&r.vertex_map, &r.face_map)),
                        warnings,
                        ..Default::default()
                    })
                })
            }
            Command::ConvexHull {
                object,
                vertices,
                faces,
                name,
                join_triangles,
                face_threshold_deg,
                shape_threshold_deg,
            } => {
                let idx = self.require(&object)?;
                let ft = angle_deg("face_threshold_deg", face_threshold_deg, 40.0)?;
                let st = angle_deg("shape_threshold_deg", shape_threshold_deg, 40.0)?;
                if let Some(n) = &name {
                    self.check_new_name(n)?;
                }
                let field = match (&vertices, &faces) {
                    (Some(_), _) => "vertices",
                    (None, Some(_)) => "faces",
                    _ => "object",
                };
                let ids = self.eb_vertices(idx, vertices, faces)?;
                let mut hull = convex_hull_mesh_vertices(&self.objects[idx].mesh, ids.as_deref())
                    .map_err(|e| match e {
                        HullError::TooFewPoints { points } => CommandError::invalid_with(
                            field,
                            format!("a hull needs at least 4 points, got {points}"),
                            ">= 4 vertices, not all in one plane",
                            "choose more vertices",
                        ),
                        HullError::Degenerate { kind } => CommandError::invalid_with(
                            field,
                            format!("the points are {kind}, so they have no 3D hull"),
                            ">= 4 vertices, not all in one plane",
                            "add a vertex off their plane; for a flat outline use fill on its boundary",
                        ),
                        e => failed("convex_hull", e),
                    })?;
                let tris = hull.mesh.num_faces();
                if join_triangles.unwrap_or(true) {
                    tris_to_quads(
                        &mut hull.mesh,
                        None,
                        &TrisToQuadsOptions {
                            face_threshold_deg: ft,
                            shape_threshold_deg: st,
                            ..Default::default()
                        },
                    );
                }
                let mut info = HullInfo {
                    object: name.clone().unwrap_or_else(|| object.clone()),
                    hull_vertices: hull.hull_vertices.len(),
                    triangles: tris,
                    faces: hull.mesh.num_faces(),
                    interior_points: hull.interior_points,
                };
                if let Some(n) = name {
                    self.insert_object(tx, n.clone(), hull.mesh, None);
                    let new = self.objects.len() - 1;
                    let mut res = self.base_result(op, new);
                    res.created_objects = vec![n.clone()];
                    res.changed_objects = vec![n];
                    res.hull = Some(info);
                    return Ok(res);
                }
                let chosen: Option<Vec<bool>> = ids.as_ref().map(|v| {
                    let m = &self.objects[idx].mesh;
                    let mut mark = vec![false; m.vertex_slots()];
                    for x in v {
                        mark[x.index()] = true;
                    }
                    mark
                });
                let mut res = self.run_edit(tx, op, idx, |m| {
                    let out = match &chosen {
                        None => hull.mesh,
                        Some(mark) => {
                            // Faces made only of chosen vertices are replaced
                            // by the hull; the rest stays.
                            let part: Vec<u32> = (0..m.face_slots())
                                .map(|f| {
                                    let f = FaceId(f as u32);
                                    if m.is_face_alive(f) && m.face_vertices(f).any(|v| !mark[v.index()])
                                    {
                                        0
                                    } else {
                                        u32::MAX
                                    }
                                })
                                .collect();
                            let keep = split_parts(m, &part, 1).pop().expect("one part");
                            crate::ops::join_meshes(&[&keep, &hull.mesh])
                                .map_err(|e| failed("convex_hull", e))?
                        }
                    };
                    let remap = Remap {
                        vertices: vec![u32::MAX; m.vertex_slots()],
                        halfedges: Vec::new(),
                        faces: vec![u32::MAX; m.face_slots()],
                    };
                    *m = out;
                    Ok(OpOutcome {
                        remap: Some(remap),
                        ..Default::default()
                    })
                })?;
                // Shape keys: the hull's vertices are new, so the whole hull
                // drops the object's keys; a partial hull keeps them on the
                // rest (the hull part gets zero offsets).
                let ob = self.obj_mut(idx);
                if !ob.shape_keys.is_empty() {
                    if chosen.is_none() {
                        let names: Vec<String> =
                            ob.shape_keys.drain(..).map(|k| k.name).collect();
                        for n in &names {
                            crate::shape_keys::remove_offsets(&mut ob.mesh, n);
                        }
                        res.warnings.push(format!(
                            "convex_hull: the hull replaced every vertex, so the object's {} shape key(s) were removed ({})",
                            names.len(),
                            names.join(", ")
                        ));
                    } else {
                        res.warnings.push(
                            "convex_hull: the hull part does not follow the object's shape keys (its offsets are zero); the rest keeps them"
                                .to_string(),
                        );
                    }
                }
                info.object = object;
                res.hull = Some(info);
                Ok(res)
            }
            Command::Spin {
                object,
                faces,
                axis,
                center,
                angle_deg,
                steps,
                merge,
            } => {
                let idx = self.require(&object)?;
                let axis = axis_vec(axis)?;
                let center = finite3("center", center.unwrap_or([0.0; 3]))?;
                let a = angle_deg.unwrap_or(360.0);
                if !(a.is_finite() && a != 0.0 && a.abs() <= 3600.0) {
                    return Err(CommandError::invalid_with(
                        "angle_deg",
                        format!("must be in -3600..=3600 and not 0, got {a}"),
                        "-3600..=3600, not 0",
                        "360 is a full turn; for a helix that climbs use screw",
                    ));
                }
                let steps = steps.unwrap_or(12);
                if !(1..=MAX_SPIN_STEPS).contains(&steps) {
                    return Err(CommandError::invalid_with(
                        "steps",
                        format!("must be in 1..={MAX_SPIN_STEPS}, got {steps}"),
                        format!("1..={MAX_SPIN_STEPS}"),
                        "12 to 32 steps make a smooth full turn",
                    ));
                }
                let opts = SpinOptions {
                    center,
                    axis,
                    angle_deg: a,
                    steps,
                    offset: 0.0,
                    merge_full_turn: merge.unwrap_or(true),
                };
                self.spin_run(tx, op, idx, faces, &opts)
            }
            Command::Screw {
                object,
                faces,
                offset,
                axis,
                center,
                turns,
                steps,
            } => {
                let idx = self.require(&object)?;
                let axis = axis_vec(axis)?;
                let center = finite3("center", center.unwrap_or([0.0; 3]))?;
                if !(offset.is_finite() && in_coord_range(offset)) {
                    return Err(CommandError::invalid_with(
                        "offset",
                        format!("must be finite and within ±1e9, got {offset}"),
                        "-1e9..=1e9",
                        "the distance along the axis per turn, e.g. 0.2 for a spring",
                    ));
                }
                let t = turns.unwrap_or(1.0);
                if !(t.is_finite() && t.abs() >= 0.01 && t.abs() <= 100.0) {
                    return Err(CommandError::invalid_with(
                        "turns",
                        format!("must be within ±0.01..=100, got {t}"),
                        "0.01..=100 (negative: the other way)",
                        "",
                    ));
                }
                let per = steps.unwrap_or(12);
                let total = (per as f64 * t.abs() as f64).ceil();
                if per == 0 || total > MAX_SPIN_STEPS as f64 {
                    return Err(CommandError::invalid_with(
                        "steps",
                        format!(
                            "steps per turn x turns must be in 1..={MAX_SPIN_STEPS}, got {per} x {}",
                            t.abs()
                        ),
                        format!("1..={MAX_SPIN_STEPS} in all"),
                        "use fewer steps per turn or fewer turns",
                    ));
                }
                let opts = SpinOptions {
                    center,
                    axis,
                    angle_deg: 360.0 * t,
                    steps: (total as u32).max(1),
                    offset,
                    merge_full_turn: false,
                };
                self.spin_run(tx, op, idx, faces, &opts)
            }
            _ => unreachable!("edit_b_cmd gets the wave-2 edit commands only"),
        }
    }

    fn spin_run(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        idx: usize,
        faces: Option<Vec<u32>>,
        opts: &SpinOptions,
    ) -> Result<CommandResult, CommandError> {
        let fs: Vec<FaceId> = self
            .eb_faces(idx, faces)?
            .into_iter()
            .map(FaceId::new)
            .collect();
        if fs.is_empty() {
            return Err(CommandError::invalid_with(
                "faces",
                "the object has no faces to spin",
                "face ids",
                "make a profile first, e.g. a grid or a circle",
            ));
        }
        let mut notes = Vec::new();
        let mut res = self.run_edit(tx, op, idx, |m| {
            let r = spin(m, &fs, opts).map_err(|e| match e {
                crate::ops::SpinError::NoBorder => CommandError::invalid_with(
                    "faces",
                    e.to_string(),
                    "faces with an open border",
                    "spin a flat profile (a grid or circle), or select part of the object",
                ),
                e => failed(op, e),
            })?;
            if r.on_axis > 0 {
                notes.push(format!(
                    "{op}: {} vertices on the axis were not copied (their walls are triangles)",
                    r.on_axis
                ));
            }
            Ok(OpOutcome {
                remap: Some(remap_of(&r.vertex_map, &r.face_map)),
                select_faces: (!r.end_faces.is_empty()).then_some(r.end_faces),
                ..Default::default()
            })
        })?;
        res.warnings.extend(notes);
        Ok(res)
    }

    fn separate(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        by: SeparateMode,
        faces: Option<Vec<u32>>,
        name: Option<String>,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&object)?;
        if faces.is_some() && by != SeparateMode::Selected {
            return Err(CommandError::invalid_with(
                "faces",
                "only applies with by: selected",
                "no faces with by: loose or material",
                "drop faces, or use by: selected",
            ));
        }
        if let Some(n) = &name {
            if n.trim().is_empty() {
                return Err(CommandError::invalid("name", "must not be empty"));
            }
        }
        let m = &self.objects[idx].mesh;
        let (keep, parts): (Mesh, Vec<Mesh>) = match by {
            SeparateMode::Selected => {
                let fs = self.resolve_faces(idx, faces)?;
                let mut part = vec![0u32; m.face_slots()];
                for &f in &fs {
                    part[f as usize] = 1;
                }
                if fs.len() == m.num_faces() {
                    let mut res = self.base_result(op, idx);
                    res.warnings.push(format!(
                        "separate: every face of '{object}' is chosen, so it would be left empty; nothing changed (duplicate or rename_object instead)"
                    ));
                    return Ok(res);
                }
                let mut p = split_parts(m, &part, 2);
                let new = p.pop().expect("two parts");
                (p.pop().expect("two parts"), vec![new])
            }
            SeparateMode::Loose => {
                let mut p = split_loose(m);
                if p.len() < 2 {
                    let mut res = self.base_result(op, idx);
                    res.warnings.push(format!(
                        "separate: '{object}' is one connected part; nothing to separate"
                    ));
                    return Ok(res);
                }
                let first = p.remove(0);
                (first, p)
            }
            SeparateMode::Material => {
                let mut p: Vec<Mesh> = split_by_material(m).into_iter().map(|(_, m)| m).collect();
                if p.len() < 2 {
                    let mut res = self.base_result(op, idx);
                    res.warnings.push(format!(
                        "separate: every face of '{object}' has the same material; nothing to separate"
                    ));
                    return Ok(res);
                }
                let first = p.remove(0);
                (first, p)
            }
        };
        let src = SessionObject::clone(&self.objects[idx]);
        self.save_object(tx, &object);
        {
            let o = self.obj_mut(idx);
            o.mesh = keep;
            o.selection = super::Selection::empty();
        }
        let base = name.unwrap_or_else(|| object.clone());
        let names = self.unique_names(&base, parts.len());
        let mut created = Vec::with_capacity(parts.len());
        for (mesh, n) in parts.into_iter().zip(names) {
            self.insert_new_object(tx, n.clone(), mesh, src.skeleton.clone());
            let new = self.objects.len() - 1;
            let o = self.obj_mut(new);
            o.uv0_generated = src.uv0_generated;
            o.pose = src.pose.clone();
            o.modifiers = src.modifiers.clone();
            // The pieces keep their vertices' offset layers: keep the keys.
            o.shape_keys = src.shape_keys.clone();
            // A split hidden cutter is still a cutter: the pieces stay hidden.
            o.hidden = src.hidden;
            self.copy_placement(&src, new);
            created.push(n);
        }
        let mut res = self.base_result(op, idx);
        res.renumbered = true;
        res.changed_objects = std::iter::once(object).chain(created.iter().cloned()).collect();
        res.created_objects = created;
        Ok(res)
    }
}
