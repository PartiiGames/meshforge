//! Curve objects: `curve_create`, `curve_edit` and `curve_to_mesh`
//! ([`crate::curve`]).
//!
//! A curve object is a [`SessionObject`] with an empty mesh and a
//! [`Curve`]. It takes part in undo, checkpoints, `delete_object`,
//! `rename_object`, `set_visibility` and `query` like any object; mesh
//! commands refuse it and name `curve_to_mesh`. Other objects refer to it
//! by name: `curve_deform` modifiers read it live, `curve_to_mesh` (as the
//! object, profile or taper) and `create_text` read it once.

use super::types::*;
use super::{Saved, Session, SessionObject};
use crate::curve::mesh::MAX_BEVEL_RESOLUTION;
use crate::curve::{
    self, Curve, CurveMeshOptions, CurvePoint, Fill, HandleType, Part, Profile, Spline, SplineType,
};
use crate::math::{add, sub, Point3};
use std::sync::Arc;

/// Most splines a curve may have.
const MAX_SPLINES: usize = 100_000;

fn spline_field(i: usize, f: &str) -> String {
    format!("splines[{i}].{f}")
}

/// Why a check of [`Curve`] or [`Spline`] failed, as a command error on
/// `field`.
fn curve_error(field: String, reason: String) -> CommandError {
    let (valid, hint) = match field.rsplit('.').next().unwrap_or("") {
        "resolution" => ("1..=1024", "12 is smooth; use 4 to 6 for game props"),
        "order" => (
            "2..=6",
            "4 (cubic) is the usual choice; 2 gives straight lines",
        ),
        "weights" => ("1e-6..=1e6", "1 is neutral; larger pulls the curve closer"),
        "radius" => ("0..=1e6", "1 is neutral; 0 closes the curve to a point"),
        "tilt_deg" => ("a finite number of degrees", "e.g. 45"),
        _ => (
            "finite coordinates within -1e9..=1e9",
            "give [x, y, z] in scene units",
        ),
    };
    CommandError::invalid_with(&field, reason, valid, hint)
}

/// A per-point list must have one entry per point.
fn per_point<T>(i: usize, f: &str, v: &Option<Vec<T>>, n: usize) -> Result<(), CommandError> {
    match v {
        Some(v) if v.len() != n => Err(CommandError::invalid_with(
            &spline_field(i, f),
            format!("has {} entries for {n} points", v.len()),
            format!("{n} entries, one per point"),
            "give one entry per point, or leave the field out",
        )),
        _ => Ok(()),
    }
}

fn bezier_only(i: usize, a: &SplineArg) -> Result<(), CommandError> {
    let given = [
        ("handles", a.handles.is_some()),
        ("handles_right", a.handles_right.is_some()),
        ("left", a.left.is_some()),
        ("right", a.right.is_some()),
    ];
    for (f, g) in given {
        if g {
            return Err(CommandError::invalid_with(
                &spline_field(i, f),
                "only applies to bezier splines",
                "a spline of \"type\":\"bezier\"",
                "drop it, or set type to bezier",
            ));
        }
    }
    Ok(())
}

/// One spline from its arguments.
fn spline_of(i: usize, a: &SplineArg, resolution: u32) -> Result<Spline, CommandError> {
    let n = a.points.len();
    per_point(i, "left", &a.left, n)?;
    per_point(i, "right", &a.right, n)?;
    per_point(i, "tilt_deg", &a.tilt_deg, n)?;
    per_point(i, "radius", &a.radius, n)?;
    per_point(i, "weights", &a.weights, n)?;
    if a.kind != SplineType::Bezier {
        bezier_only(i, a)?;
    }
    if a.kind != SplineType::Nurbs {
        for (f, g) in [
            ("order", a.order.is_some()),
            ("endpoint", a.endpoint.is_some()),
            ("weights", a.weights.is_some()),
        ] {
            if g {
                return Err(CommandError::invalid_with(
                    &spline_field(i, f),
                    "only applies to nurbs splines",
                    "a spline of \"type\":\"nurbs\"",
                    "drop it, or set type to nurbs",
                ));
            }
        }
    }
    if a.cyclic && a.endpoint == Some(true) {
        return Err(CommandError::invalid_with(
            &spline_field(i, "endpoint"),
            "a cyclic spline has no ends to reach",
            "endpoint without cyclic",
            "drop endpoint or cyclic",
        ));
    }
    // Handles that are given without a type are free.
    let default = if a.left.is_some() || a.right.is_some() {
        HandleType::Free
    } else {
        HandleType::Auto
    };
    let types = |f: &str, h: &HandleArg| -> Result<Vec<HandleType>, CommandError> {
        match h {
            HandleArg::All(t) => Ok(vec![*t; n]),
            HandleArg::PerPoint(v) if v.len() == n => Ok(v.clone()),
            HandleArg::PerPoint(v) => Err(CommandError::invalid_with(
                &spline_field(i, f),
                format!("has {} entries for {n} points", v.len()),
                format!("one handle type, or {n} of them"),
                "give one type for every point, or one per point",
            )),
        }
    };
    let left_types = match &a.handles {
        Some(h) => types("handles", h)?,
        None => vec![default; n],
    };
    let right_types = match &a.handles_right {
        Some(h) => types("handles_right", h)?,
        None => left_types.clone(),
    };
    let mut s = Spline {
        kind: a.kind,
        points: Vec::with_capacity(n),
        cyclic: a.cyclic,
        order: a.order.unwrap_or(4),
        endpoint: a.endpoint.unwrap_or(true),
        resolution: a.resolution.unwrap_or(resolution),
    };
    for (k, &pos) in a.points.iter().enumerate() {
        let mut p = CurvePoint::new(pos);
        if a.kind == SplineType::Bezier {
            p.left_type = left_types[k];
            p.right_type = right_types[k];
            let (l, r) = (
                a.left.as_ref().map(|v| v[k]),
                a.right.as_ref().map(|v| v[k]),
            );
            let given = |t: HandleType| matches!(t, HandleType::Free | HandleType::Aligned);
            // One side given: the other mirrors it.
            let mirror = |h: Point3| sub(add(pos, pos), h);
            for (f, t, own, other) in [("left", p.left_type, l, r), ("right", p.right_type, r, l)] {
                if given(t) && own.is_none() && other.is_none() {
                    return Err(CommandError::invalid_with(
                        &spline_field(i, f),
                        format!("point {k} has a free or aligned handle but no position for it"),
                        "one [x, y, z] handle position per point",
                        "give left and right (one of them is enough: the other mirrors it), or use auto or vector handles",
                    ));
                }
            }
            p.left = l.or(r.map(mirror)).unwrap_or(pos);
            p.right = r.or(l.map(mirror)).unwrap_or(pos);
        }
        if let Some(v) = &a.tilt_deg {
            p.tilt_deg = v[k];
        }
        if let Some(v) = &a.radius {
            p.radius = v[k];
        }
        if let Some(v) = &a.weights {
            p.weight = v[k];
        }
        s.points.push(p);
    }
    s.check()
        .map_err(|(f, r)| curve_error(spline_field(i, f), r))?;
    s.update_handles();
    Ok(s)
}

fn splines_of(v: &[SplineArg], resolution: u32) -> Result<Vec<Spline>, CommandError> {
    if v.is_empty() || v.len() > MAX_SPLINES {
        return Err(CommandError::invalid_with(
            "splines",
            format!("has {} splines", v.len()),
            format!("1..={MAX_SPLINES} splines"),
            "e.g. [{\"points\":[[0,0,0],[1,1,0],[2,0,0]]}]",
        ));
    }
    v.iter()
        .enumerate()
        .map(|(i, a)| spline_of(i, a, resolution))
        .collect()
}

fn check_curve(c: &Curve) -> Result<(), CommandError> {
    c.check()
        .map_err(|(i, f, r)| curve_error(spline_field(i, f), r))
}

fn flat_warning(c: &Curve, out: &mut Vec<String>) {
    if c.flat
        && c.splines
            .iter()
            .flat_map(|s| &s.points)
            .any(|p| p.pos[2] != 0.0)
    {
        out.push("the curve is flat: z of its points is read as 0".into());
    }
}

/// The curve a `curve_create` makes.
fn build_curve(
    splines: &[SplineArg],
    resolution: Option<u32>,
    flat: bool,
    twist: Option<curve::TwistMode>,
) -> Result<Curve, CommandError> {
    let res = resolution.unwrap_or(12);
    if !(1..=curve::MAX_RESOLUTION).contains(&res) {
        return Err(curve_error(
            "resolution".into(),
            format!("must be 1..=1024, got {res}"),
        ));
    }
    let c = Curve {
        splines: splines_of(splines, res)?,
        twist: twist.unwrap_or_default(),
        flat,
    };
    check_curve(&c)?;
    Ok(c)
}

/// `curve_to_mesh`'s arguments besides names.
struct Shape {
    profiles: Vec<Profile>,
    taper: Option<Arc<Curve>>,
    bevel_depth: f64,
    bevel_resolution: u32,
    extrude: f64,
    offset: f64,
    taper_mode: curve::TaperMode,
    caps: bool,
    fill: Fill,
}

impl Shape {
    fn options(&self) -> CurveMeshOptions<'_> {
        CurveMeshOptions {
            bevel_depth: self.bevel_depth,
            bevel_resolution: self.bevel_resolution,
            extrude: self.extrude,
            offset: self.offset,
            profiles: &self.profiles,
            taper: self.taper.as_deref(),
            taper_mode: self.taper_mode,
            caps: self.caps,
            fill: self.fill,
        }
    }
}

impl Session {
    /// The curve of curve object `name` (named by `field`).
    pub(super) fn curve_named(&self, field: &str, name: &str) -> Result<Arc<Curve>, CommandError> {
        let i = self.require(name)?;
        self.objects[i].curve.clone().ok_or_else(|| {
            let have: Vec<&str> = self
                .objects
                .iter()
                .filter(|o| o.curve.is_some())
                .map(|o| o.name.as_str())
                .collect();
            CommandError::invalid_with(
                field,
                format!("{name} is not a curve object"),
                if have.is_empty() {
                    "a curve object (there is none yet)".to_string()
                } else {
                    format!("a curve object: {}", have.join(", "))
                },
                "make one with curve_create",
            )
        })
    }

    fn curve_shape(&self, cmd: &Command) -> Result<(Arc<Curve>, Shape), CommandError> {
        let Command::CurveToMesh {
            object,
            name: _,
            bevel_depth,
            bevel_resolution,
            extrude,
            offset,
            profile,
            profile_object,
            taper,
            taper_mode,
            caps,
            fill,
        } = cmd
        else {
            unreachable!("curve_shape gets curve_to_mesh");
        };
        let c = self.curve_named("object", object)?;
        let size = |f: &str, v: Option<f32>, lo: f32| -> Result<f64, CommandError> {
            let x = v.unwrap_or(0.0);
            if x.is_finite() && x >= lo && super::in_coord_range(x) {
                Ok(x as f64)
            } else {
                Err(CommandError::invalid_with(
                    f,
                    format!(
                        "must be {}a number up to 1e9, got {x}",
                        if lo == 0.0 { ">= 0 and " } else { "" }
                    ),
                    if lo == 0.0 { "0..=1e9" } else { "-1e9..=1e9" },
                    "in scene units, e.g. 0.05",
                ))
            }
        };
        let br = bevel_resolution.unwrap_or(4);
        if br > MAX_BEVEL_RESOLUTION {
            return Err(CommandError::invalid_with(
                "bevel_resolution",
                format!("must be 0..={MAX_BEVEL_RESOLUTION}, got {br}"),
                format!("0..={MAX_BEVEL_RESOLUTION}"),
                "a round bevel has 2 x (bevel_resolution + 2) sides: 2 to 6 suits props",
            ));
        }
        let mut profiles = Vec::new();
        let mut field = "profile";
        if profile.is_some() && profile_object.is_some() {
            return Err(CommandError::invalid(
                "profile_object",
                "give profile or profile_object, not both",
            ));
        }
        if let Some(p) = profile {
            if p.len() < 3 {
                return Err(CommandError::invalid_with(
                    "profile",
                    format!("has {} points", p.len()),
                    "3 or more [right, up] points",
                    "a closed outline as seen along the curve, e.g. [[-0.1,0],[0.1,0],[0,0.1]]; an open one can be a curve object (profile_object)",
                ));
            }
            profiles.push(Profile {
                points: p.iter().map(|q| q.map(|x| x as f64)).collect(),
                closed: true,
            });
        }
        if let Some(n) = profile_object {
            field = "profile_object";
            profiles = curve::profiles_of(&*self.curve_named(field, n)?);
            if profiles.is_empty() {
                return Err(CommandError::invalid(
                    field,
                    format!("{n} has no spline with two distinct points"),
                ));
            }
        }
        if !profiles.is_empty() {
            for (f, given) in [
                ("bevel_depth", bevel_depth.is_some()),
                ("bevel_resolution", bevel_resolution.is_some()),
                ("extrude", extrude.is_some()),
            ] {
                if given {
                    return Err(CommandError::invalid_with(
                        f,
                        format!(
                            "does not apply with {field}: the profile is the whole cross-section"
                        ),
                        format!("{field} alone, or bevel_depth and extrude"),
                        "draw the thickness into the profile",
                    ));
                }
            }
            for q in &mut profiles {
                check_profile(field, q)?;
            }
        }
        if taper.is_none() && taper_mode.is_some() {
            return Err(CommandError::invalid(
                "taper_mode",
                "only applies with taper",
            ));
        }
        let taper = match taper {
            Some(n) => Some(self.curve_named("taper", n)?),
            None => None,
        };
        let fill_mode = fill.unwrap_or_default();
        let outlines = c.flat && fill_mode != Fill::None && c.splines.iter().any(|s| s.cyclic);
        if fill.is_some_and(|f| f != Fill::None) && !c.flat {
            return Err(CommandError::invalid_with(
                "fill",
                format!("{object} is not flat"),
                "a flat curve, or \"fill\":\"none\"",
                "set \"flat\":true on the curve (curve_edit) to fill its closed splines",
            ));
        }
        if offset.is_some() && !outlines {
            return Err(CommandError::invalid_with(
                "offset",
                "only moves the filled outlines of a flat curve",
                "a flat curve with closed splines",
                "drop offset",
            ));
        }
        let shape = Shape {
            profiles,
            taper,
            bevel_depth: size("bevel_depth", *bevel_depth, 0.0)?,
            bevel_resolution: br,
            extrude: size("extrude", *extrude, 0.0)?,
            offset: size("offset", *offset, f32::MIN)?,
            taper_mode: taper_mode.unwrap_or_default(),
            caps: caps.unwrap_or(true),
            fill: fill_mode,
        };
        Ok((c, shape))
    }

    /// Upper bound of the faces a `curve_to_mesh` makes (`None`: its
    /// arguments are invalid, which the command reports).
    pub(super) fn predict_curve_mesh(&self, cmd: &Command) -> Option<u64> {
        let (c, s) = self.curve_shape(cmd).ok()?;
        Some(curve::predict_curve_faces(&c, &s.options()))
    }

    fn curve_result(&self, op: &str, idx: usize) -> CommandResult {
        let o = &self.objects[idx];
        let info = curve_info(o.curve.as_ref().expect("curve object"));
        CommandResult {
            op: op.into(),
            object: Some(o.name.clone()),
            changed_objects: vec![o.name.clone()],
            stats: Some(Stats {
                bbox: info.1.map(super::bbox_info),
                ..Default::default()
            }),
            curve: Some(info.0),
            ..Default::default()
        }
    }

    #[inline(never)]
    pub(super) fn curve_cmd(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        match cmd {
            Command::CurveCreate {
                splines,
                name,
                resolution,
                flat,
                twist,
            } => {
                let c = build_curve(&splines, resolution, flat, twist)?;
                let name = match name {
                    Some(n) => {
                        self.check_new_name(&n)?;
                        n
                    }
                    None => self.unique_name("curve"),
                };
                let mut warnings = Vec::new();
                flat_warning(&c, &mut warnings);
                self.insert_object(tx, name.clone(), crate::Mesh::new(), None);
                let i = self.objects.len() - 1;
                self.obj_mut(i).curve = Some(Arc::new(c));
                let mut r = self.curve_result(op, i);
                r.created_objects = vec![name];
                r.warnings = warnings;
                Ok(r)
            }
            Command::CurveEdit {
                object,
                splines,
                spline,
                points,
                cyclic,
                order,
                endpoint,
                resolution,
                flat,
                twist,
                translate,
            } => {
                let mut c = (*self.curve_named("object", &object)?).clone();
                let i = self.require(&object)?;
                if let Some(v) = &splines {
                    for (f, g) in [("spline", spline.is_some()), ("points", points.is_some())] {
                        if g {
                            return Err(CommandError::invalid(
                                f,
                                "splines replaces every spline; edit points in another command",
                            ));
                        }
                    }
                    let res = c.splines.first().map_or(12, |s| s.resolution);
                    c.splines = splines_of(v, res)?;
                }
                let n = c.splines.len();
                let k = spline.unwrap_or(0) as usize;
                if k >= n {
                    return Err(CommandError::invalid_with(
                        "spline",
                        format!("{k} is not a spline of {object} (it has {n})"),
                        format!("0..={}", n.saturating_sub(1)),
                        "splines count from 0",
                    ));
                }
                if let Some(v) = &points {
                    edit_points(&mut c.splines[k], v)?;
                }
                // Settings: one spline when it is named, else all.
                let range = if spline.is_some() { k..k + 1 } else { 0..n };
                for s in &mut c.splines[range] {
                    let nurbs = s.kind == SplineType::Nurbs;
                    for (f, g) in [("order", order.is_some()), ("endpoint", endpoint.is_some())] {
                        if g && !nurbs {
                            return Err(CommandError::invalid_with(
                                f,
                                "only applies to nurbs splines",
                                "a nurbs spline",
                                "name one with spline",
                            ));
                        }
                    }
                    if let Some(x) = cyclic {
                        // `endpoint` stays: it says how the spline ends
                        // when it is open again.
                        s.cyclic = x;
                    }
                    if let Some(x) = order {
                        s.order = x;
                    }
                    if let Some(x) = endpoint {
                        if x && s.cyclic {
                            return Err(CommandError::invalid(
                                "endpoint",
                                "a cyclic spline has no ends to reach",
                            ));
                        }
                        s.endpoint = x;
                    }
                    if let Some(x) = resolution {
                        s.resolution = x;
                    }
                }
                if let Some(t) = translate {
                    let t = super::finite3("translate", t)?;
                    for p in c.splines.iter_mut().flat_map(|s| &mut s.points) {
                        p.pos = add(p.pos, t);
                        p.left = add(p.left, t);
                        p.right = add(p.right, t);
                    }
                }
                if let Some(f) = flat {
                    c.flat = f;
                }
                if let Some(t) = twist {
                    c.twist = t;
                }
                c.check().map_err(|(i, f, r)| {
                    let own = matches!(f, "order" | "resolution") && splines.is_none();
                    curve_error(
                        if own {
                            f.to_string()
                        } else {
                            spline_field(i, f)
                        },
                        r,
                    )
                })?;
                c.splines.iter_mut().for_each(Spline::update_handles);
                let mut warnings = Vec::new();
                flat_warning(&c, &mut warnings);
                self.save_object(tx, &object);
                self.obj_mut(i).curve = Some(Arc::new(c));
                let mut r = self.curve_result(op, i);
                r.warnings = warnings;
                Ok(r)
            }
            cmd @ Command::CurveToMesh { .. } => self.curve_to_mesh_cmd(tx, op, &cmd),
            _ => unreachable!("curve_cmd gets curve ops"),
        }
    }

    fn curve_to_mesh_cmd(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        cmd: &Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::CurveToMesh { object, name, .. } = cmd else {
            unreachable!("checked by the caller");
        };
        let (c, shape) = self.curve_shape(cmd)?;
        if let Some(n) = name {
            self.check_new_name(n)?;
        }
        let out = curve::curve_to_mesh(&c, &shape.options()).map_err(|(f, why)| {
            let hint = match f {
                "bevel_depth" => "e.g. \"bevel_depth\":0.05 for a round tube, \"extrude\":0.1 for a ribbon, or a profile",
                "fill" if why == curve::mesh::TOO_MUCH => "lower the curve's resolution with curve_edit, separate outlines that cross, or split the curve into several objects",
                "fill" => "closed splines need at least three points not on one line; or pass \"fill\":\"none\"",
                "taper" => "a taper is a curve whose height y over x gives the scale, e.g. points [[0,1,0],[1,0,0]]",
                "resolution" => "lower the curve's resolution with curve_edit",
                "profile" => "pass \"fill\":\"none\" with the profile",
                _ => "give the spline at least two different points (curve_edit)",
            };
            let f = if f == "profile" && shape_has_object(cmd) { "profile_object" } else { f };
            CommandError::invalid_with(f, why, "a curve and options that make a surface", hint)
        })?;
        let mut mesh = out.mesh;
        // Outlines that cross are merged, which may add faces past the
        // prediction.
        let hint =
            "separate the outlines that cross, or lower the curve's resolution with curve_edit";
        self.check_budget_faces(op, mesh.num_faces() as u64, None, hint)?;
        // Face tags: `side`, `cap` with `cap_start` / `cap_end`, `front`,
        // `back` and `bevel`.
        for (part, tag) in [
            (Part::Side, "side"),
            (Part::CapStart, "cap_start"),
            (Part::CapEnd, "cap_end"),
            (Part::Front, "front"),
            (Part::Back, "back"),
            (Part::Bevel, "bevel"),
        ] {
            let ids: Vec<u32> = out
                .parts
                .iter()
                .filter(|p| p.0 == part)
                .flat_map(|p| p.1[0]..p.1[0] + p.1[1])
                .collect();
            if ids.is_empty() {
                continue;
            }
            super::tags::set(&mut mesh, &ids, tag, true);
            if matches!(part, Part::CapStart | Part::CapEnd) {
                super::tags::set(&mut mesh, &ids, "cap", true);
            }
        }
        let closed = mesh.boundary_loops().is_empty();
        let name = match name {
            Some(n) => n.clone(),
            None => self.unique_name(&format!("{object}_mesh")),
        };
        self.insert_object(tx, name.clone(), mesh, None);
        let i = self.objects.len() - 1;
        self.obj_mut(i).uv0_generated = true;
        let mut r = self.base_result(op, i);
        r.created_objects = vec![name.clone()];
        r.changed_objects = vec![name];
        r.closed = Some(closed);
        r.warnings = out.warnings;
        if !out.skipped.is_empty() {
            r.warnings.push(format!(
                "spline(s) {} left out: fewer than two distinct points",
                out.skipped
                    .iter()
                    .take(8)
                    .map(|i| i.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        Ok(r)
    }

    /// Refuses mesh commands on curve objects (their mesh is empty).
    pub(super) fn curve_operand_error(
        &self,
        op: &str,
        key: &str,
        name: &str,
    ) -> Option<CommandError> {
        let i = self.find(name)?;
        self.objects[i].curve.as_ref()?;
        Some(CommandError::invalid_with(
            key,
            format!("{name} is a curve object; {op} works on meshes"),
            "a mesh object",
            "curve_to_mesh makes a mesh of it; a curve object takes curve_edit, rename_object, set_visibility and delete_object",
        ))
    }
}

fn shape_has_object(cmd: &Command) -> bool {
    matches!(
        cmd,
        Command::CurveToMesh {
            profile_object: Some(_),
            ..
        }
    )
}

/// A cross-section ready to sweep: finite, repeats dropped, enough points,
/// and an outline that does not collapse.
fn check_profile(field: &str, p: &mut Profile) -> Result<(), CommandError> {
    if p.points
        .iter()
        .flatten()
        .any(|x| !(x.is_finite() && x.abs() <= 1e9))
    {
        return Err(CommandError::invalid_with(
            field,
            "has a coordinate that is not finite or is past 1e9",
            "finite [right, up] points",
            "",
        ));
    }
    p.points.dedup();
    if p.closed {
        while p.points.len() > 1 && p.points.first() == p.points.last() {
            p.points.pop();
        }
    }
    let n = p.points.len();
    let need = if p.closed { 3 } else { 2 };
    let area: f64 = (0..n)
        .map(|i| {
            let (a, b) = (p.points[i], p.points[(i + 1) % n]);
            a[0] * b[1] - a[1] * b[0]
        })
        .sum();
    if n < need || (p.closed && area == 0.0) {
        return Err(CommandError::invalid_with(
            field,
            "encloses no area",
            "an outline of at least 3 points not on one line",
            "e.g. [[-0.1,0],[0.1,0],[0,0.1]]",
        ));
    }
    Ok(())
}

/// `curve_edit`'s `points` on one spline.
fn edit_points(s: &mut Spline, v: &[CurvePointArg]) -> Result<(), CommandError> {
    let n = s.points.len();
    for (e, a) in v.iter().enumerate() {
        let f = |k: &str| format!("points[{e}].{k}");
        let Some(p) = s.points.get_mut(a.index as usize) else {
            return Err(CommandError::invalid_with(
                &f("index"),
                format!("{} is not a point of the spline (it has {n})", a.index),
                format!("0..={}", n.saturating_sub(1)),
                "points count from 0",
            ));
        };
        let to = match (a.position, a.offset) {
            (Some(_), Some(_)) => {
                return Err(CommandError::invalid(
                    &f("offset"),
                    "give position or offset, not both",
                ))
            }
            (Some(q), None) => Some(q),
            (None, Some(d)) => Some(add(p.pos, d)),
            (None, None) => None,
        };
        if let Some(q) = to {
            // The handles move along.
            let d = sub(q, p.pos);
            p.pos = q;
            p.left = add(p.left, d);
            p.right = add(p.right, d);
        }
        let bezier = s.kind == SplineType::Bezier;
        for (k, given) in [
            ("left", a.left.is_some()),
            ("right", a.right.is_some()),
            ("handles", a.handles.is_some()),
            ("handles_right", a.handles_right.is_some()),
        ] {
            if given && !bezier {
                return Err(CommandError::invalid(
                    &f(k),
                    "only applies to bezier splines",
                ));
            }
        }
        if a.weight.is_some() && s.kind != SplineType::Nurbs {
            return Err(CommandError::invalid(
                &f("weight"),
                "only applies to nurbs splines",
            ));
        }
        if let Some(t) = a.handles {
            p.left_type = t;
            p.right_type = t;
        }
        if let Some(t) = a.handles_right {
            p.right_type = t;
        }
        // A handle that is placed by hand is no longer computed.
        let by_hand = |t: &mut HandleType| {
            if matches!(t, HandleType::Auto | HandleType::Vector) {
                *t = HandleType::Free;
            }
        };
        if let Some(h) = a.left {
            p.left = h;
            by_hand(&mut p.left_type);
        }
        if let Some(h) = a.right {
            p.right = h;
            by_hand(&mut p.right_type);
        }
        // Two aligned handles: the right one leads, so a left one placed
        // alone turns the right one.
        if a.left.is_some()
            && a.right.is_none()
            && p.left_type == HandleType::Aligned
            && p.right_type == HandleType::Aligned
        {
            let l = |h: Point3| crate::math::length(sub(h, p.pos));
            let (ll, lr) = (l(p.left), l(p.right));
            if ll > 0.0 {
                let d = crate::math::scale(sub(p.pos, p.left), lr / ll);
                p.right = add(p.pos, d);
            }
        }
        if let Some(x) = a.tilt_deg {
            p.tilt_deg = x;
        }
        if let Some(x) = a.radius {
            p.radius = x;
        }
        if let Some(x) = a.weight {
            p.weight = x;
        }
    }
    Ok(())
}

/// A curve's summary and the box of its path.
pub(super) fn curve_info(c: &Curve) -> (CurveInfo, Option<crate::Aabb>) {
    let mut bbox: Option<crate::Aabb> = None;
    let mut grow = |p: Point3| match &mut bbox {
        Some(b) => b.extend(p),
        None => bbox = Some(crate::Aabb { min: p, max: p }),
    };
    let rows: Vec<SplineInfo> = c
        .splines
        .iter()
        .map(|s| {
            let p = curve::path(s, c.twist, c.flat);
            match &p {
                Some(p) => p.points.iter().for_each(|q| grow(q.map(|x| x as f32))),
                None => s.points.iter().for_each(|q| grow(q.pos)),
            }
            SplineInfo {
                kind: s.kind,
                points: s.points.len(),
                cyclic: s.cyclic,
                length: p.map_or(0.0, |p| p.length() as f32),
            }
        })
        .collect();
    let info = CurveInfo {
        length: rows.iter().map(|r| r.length as f64).sum::<f64>() as f32,
        spline_count: rows.len(),
        splines: rows.into_iter().take(MAX_ROWS).collect(),
        flat: c.flat,
        twist: c.twist,
    };
    (info, bbox)
}

/// Splines listed one by one in a reply.
const MAX_ROWS: usize = 16;

/// A session object holding `curve`, for tests and callers that build
/// sessions by hand.
impl SessionObject {
    /// The curve of a curve object (`curve_create`).
    pub fn curve(&self) -> Option<&Curve> {
        self.curve.as_deref()
    }
}
