//! `garment`: a garment sewn from a pattern (`tshirt`) around a form, a
//! cap crown sewn and shaped on a hat block (`cap`), or the built-in dress
//! form itself (`dress_form`), as a new object.

use super::*;
use crate::attr::{AttrData, AttrDomain, UV0};
use crate::ops::garment::{
    cap_from_pattern_on, cap_pattern, dress_form, BandShape, dress_form_with_arms, tshirt, CapPanels, CapParams, CapPattern, Finish, SOFT_CROWN_HEIGHT, Panel,
    PanelEdge, Seam, Seg, TshirtParams,
};

/// The cap sizes of a `garment` command over the defaults (a custom
/// `pattern` is checked by [`cap_pattern_arg`]).
pub(super) fn cap_params(cmd: &Command) -> Result<CapParams, CommandError> {
    let Command::Garment {
        target_vertices,
        circumference,
        crown_height,
        panel_count,
        seam_allowance,
        structured,
        ..
    } = cmd
    else {
        unreachable!("cap_params takes a garment command")
    };
    let mut p = CapParams::default();
    if let Some(v) = circumference {
        p.circumference = *v;
    }
    if let Some(v) = crown_height {
        p.crown_height = *v;
    }
    if let Some(v) = seam_allowance {
        p.seam_allowance = *v;
    }
    if let Some(v) = structured {
        p.structured = *v;
        if !*v && crown_height.is_none() {
            p.crown_height = SOFT_CROWN_HEIGHT;
        }
    }
    if let Some(n) = target_vertices {
        p.target_vertices = *n;
    }
    p.panels = match panel_count {
        None | Some(6) => CapPanels::Six,
        Some(5) => CapPanels::Five,
        Some(n) => return Err(CommandError::invalid("panel_count", format!("panel_count must be 5 or 6, got {n}"))),
    };
    p.validate().map_err(garment_error)?;
    Ok(p)
}

/// Most points in all of a custom pattern's edges together.
const MAX_PATTERN_POINTS: usize = 100_000;
/// Largest |coordinate| of a cap pattern's points (m): a cap panel is a
/// few tens of centimetres.
const MAX_PATTERN_COORD: f64 = 1.0;

/// A custom cap pattern from the command's `pattern` object: panels of
/// named edges, each a polyline in metres (an edge starts where the last
/// one ended; the outline is closed and counter-clockwise seen from
/// outside), seams by panel and edge name, front panels by name.
pub(super) fn cap_pattern_arg(v: &serde_json::Value, allowance: f32) -> Result<CapPattern, CommandError> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct E {
        name: String,
        points: Vec<[f64; 2]>,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct P {
        name: String,
        edges: Vec<E>,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct S {
        a: [String; 2],
        b: [String; 2],
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Pat {
        panels: Vec<P>,
        seams: Vec<S>,
        #[serde(default)]
        front: Vec<String>,
        #[serde(default)]
        band: Vec<[String; 2]>,
    }
    let bad = |why: String| {
        CommandError::invalid_with("pattern", why, PATTERN_SHAPE, PATTERN_HINT)
    };
    let pat: Pat = serde_json::from_value(v.clone()).map_err(|e| bad(e.to_string()))?;
    if pat.panels.is_empty() {
        return Err(bad("needs at least one panel".into()));
    }
    let total: usize = pat.panels.iter().flat_map(|p| p.edges.iter()).map(|e| e.points.len()).sum();
    if total > MAX_PATTERN_POINTS {
        return Err(bad(format!("has {total} points in all; at most {MAX_PATTERN_POINTS}")));
    }
    let mut panels = Vec::with_capacity(pat.panels.len());
    let mut panel_names = std::collections::HashSet::new();
    for p in &pat.panels {
        // garment.edges keys are `panel.edge`: a '.' in a name could make
        // two edges' keys the same.
        if p.name.contains('.') {
            return Err(bad(format!("panel name {} has a '.' (garment.edges keys are panel.edge)", p.name)));
        }
        if !panel_names.insert(p.name.as_str()) {
            return Err(bad(format!("two panels are named {}", p.name)));
        }
        if p.edges.is_empty() {
            return Err(bad(format!("panel {} has no edges", p.name)));
        }
        let mut edges = Vec::with_capacity(p.edges.len());
        let mut edge_names = std::collections::HashSet::new();
        for e in &p.edges {
            if e.name.contains('.') {
                return Err(bad(format!("edge name {} of panel {} has a '.' (garment.edges keys are panel.edge)", e.name, p.name)));
            }
            if !edge_names.insert(e.name.as_str()) {
                return Err(bad(format!("panel {} has two edges named {}", p.name, e.name)));
            }
            if e.points.len() < 2 {
                return Err(bad(format!("edge {} of panel {} needs at least 2 points, got {}", e.name, p.name, e.points.len())));
            }
            if e.points.iter().flatten().any(|c| !c.is_finite() || c.abs() > MAX_PATTERN_COORD) {
                return Err(bad(format!(
                    "edge {} of panel {} has a point that is not finite or past {MAX_PATTERN_COORD} m",
                    e.name, p.name
                )));
            }
            edges.push(PanelEdge {
                name: e.name.clone(),
                segs: e.points.windows(2).map(|w| Seg::Line(w[0], w[1])).collect(),
                finish: Finish::Seam,
            });
        }
        panels.push(Panel { name: p.name.clone(), edges });
    }
    let find = |r: &[String; 2]| -> Result<(usize, usize), CommandError> {
        let pi = pat
            .panels
            .iter()
            .position(|p| p.name == r[0])
            .ok_or_else(|| bad(format!("a seam or the band names panel {}, which is not in panels", r[0])))?;
        let ei = pat.panels[pi]
            .edges
            .iter()
            .position(|e| e.name == r[1])
            .ok_or_else(|| bad(format!("a seam or the band names edge {} of panel {}, which it does not have", r[1], r[0])))?;
        Ok((pi, ei))
    };
    let edge_count: usize = pat.panels.iter().map(|p| p.edges.len()).sum();
    if pat.seams.len() > edge_count / 2 {
        return Err(bad(format!("{} seams for {edge_count} edges: a seam takes two edges", pat.seams.len())));
    }
    let mut seams = Vec::with_capacity(pat.seams.len());
    let mut sewn = std::collections::HashSet::new();
    for s in &pat.seams {
        let (a, b) = (find(&s.a)?, find(&s.b)?);
        for (r, e) in [(&s.a, a), (&s.b, b)] {
            if !sewn.insert(e) {
                return Err(bad(format!("edge {} of panel {} is in two seams", r[1], r[0])));
            }
        }
        seams.push(Seam { a, b });
    }
    let band = pat.band.iter().map(&find).collect::<Result<Vec<_>, _>>()?;
    // Unsewn edges are the band (or free).
    for (pi, p) in panels.iter_mut().enumerate() {
        for (ei, e) in p.edges.iter_mut().enumerate() {
            if !seams.iter().any(|s| s.a == (pi, ei) || s.b == (pi, ei)) {
                e.finish = Finish::Hem;
            }
        }
    }
    let mut front = vec![false; panels.len()];
    for f in &pat.front {
        let pi = pat
            .panels
            .iter()
            .position(|p| &p.name == f)
            .ok_or_else(|| bad(format!("front names panel {f}, which is not in panels")))?;
        front[pi] = true;
    }
    Ok(CapPattern::new(panels, seams, front, allowance as f64).with_band(band))
}

/// The T-shirt sizes of a `garment` command over the defaults.
pub(super) fn tshirt_params(cmd: &Command) -> Result<TshirtParams, CommandError> {
    let Command::Garment {
        target_vertices,
        chest,
        length,
        sleeve_length,
        cuff,
        neck_width,
        neck_depth,
        back_neck_depth,
        shoulder_width,
        shoulder_drop,
        armhole_depth,
        cap_height,
        fit,
        ..
    } = cmd
    else {
        unreachable!("tshirt_params takes a garment command")
    };
    let mut p = TshirtParams::default();
    let set = |dst: &mut f32, v: &Option<f32>| {
        if let Some(v) = v {
            *dst = *v;
        }
    };
    set(&mut p.chest, chest);
    set(&mut p.length, length);
    set(&mut p.sleeve_length, sleeve_length);
    set(&mut p.cuff, cuff);
    set(&mut p.neck_width, neck_width);
    set(&mut p.neck_depth, neck_depth);
    set(&mut p.back_neck_depth, back_neck_depth);
    set(&mut p.shoulder_width, shoulder_width);
    set(&mut p.shoulder_drop, shoulder_drop);
    set(&mut p.armhole_depth, armhole_depth);
    set(&mut p.cap_height, cap_height);
    if let Some(n) = target_vertices {
        p.target_vertices = *n;
    }
    if let Some(f) = fit {
        p.fit = match f {
            super::GarmentFitArg::Boxy => crate::ops::garment::Fit::Boxy,
            super::GarmentFitArg::Regular => crate::ops::garment::Fit::Regular,
            super::GarmentFitArg::Slim => crate::ops::garment::Fit::Slim,
        };
    }
    p.validate().map_err(garment_error)?;
    Ok(p)
}

fn garment_error(e: crate::ops::garment::GarmentError) -> CommandError {
    use crate::ops::garment::GarmentError as G;
    match e {
        G::BadOption(field, why) => CommandError::invalid(field, format!("{field} {why}")),
        e => CommandError::OpFailed {
            op: "garment".into(),
            reason: e.to_string(),
        },
    }
}

/// A custom pattern's errors: what is wrong with it (malformed, a panel
/// that does not mesh, spacing it cannot be sewn at) is the `pattern`
/// field's, panel and edge names kept; strict_seams stays its own field.
/// Shaping faults after sewing (the solver, the head form) are
/// `op_failed`.
fn pattern_error(e: crate::ops::garment::GarmentError) -> CommandError {
    use crate::ops::garment::GarmentError as G;
    match e {
        G::BadPattern(why) => CommandError::invalid_with("pattern", why, PATTERN_SHAPE, PATTERN_HINT),
        G::BadOption("spacing", why) => {
            CommandError::invalid_with("pattern", format!("cannot be sewn: spacing {why}"), PATTERN_SHAPE, PATTERN_HINT)
        }
        G::Mesh(panel, why) => CommandError::invalid_with(
            "pattern",
            format!("panel {panel} could not be meshed: {why}"),
            PATTERN_SHAPE,
            PATTERN_HINT,
        ),
        G::Shape(stage, why) => CommandError::OpFailed {
            op: "garment".into(),
            reason: format!("shaping the sewn cap failed ({stage}): {why}"),
        },
        e => garment_error(e),
    }
}

/// The `band_shape` argument: `{oval: [half_x, half_z]}` or `{curve:
/// [[x, z], ...]}`.
fn band_shape_arg(v: &serde_json::Value) -> Result<BandShape, CommandError> {
    const RANGE: &str = "{oval: [half_x, half_z]} or {curve: [[x, z], ...]}";
    let bad = |why: String| CommandError::invalid_with("band_shape", why, RANGE, "half axes in metres, e.g. {\"oval\": [0.095, 0.11]}");
    let o = v.as_object().filter(|o| o.len() == 1).ok_or_else(|| bad("must be an object with one key, oval or curve".into()))?;
    let num = |x: &serde_json::Value| x.as_f64().filter(|f| f.is_finite());
    let pair = |x: &serde_json::Value| -> Option<[f64; 2]> {
        let a = x.as_array().filter(|a| a.len() == 2)?;
        Some([num(&a[0])?, num(&a[1])?])
    };
    if let Some(x) = o.get("oval") {
        let [half_x, half_z] = pair(x).ok_or_else(|| bad("oval must be [half_x, half_z], two finite numbers".into()))?;
        return Ok(BandShape::Oval { half_x, half_z });
    }
    if let Some(x) = o.get("curve") {
        let a = x.as_array().ok_or_else(|| bad("curve must be an array of [x, z] points".into()))?;
        if a.len() > 10_000 {
            return Err(bad(format!("curve has {} points (at most 10000)", a.len())));
        }
        let pts = a
            .iter()
            .enumerate()
            .map(|(k, p)| pair(p).ok_or_else(|| bad(format!("curve point {k} must be [x, z], two finite numbers"))))
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(BandShape::Curve(pts));
    }
    Err(bad(format!("unknown key {:?}", o.keys().next().unwrap())))
}

const PATTERN_SHAPE: &str =
    "{panels: [{name, edges: [{name, points: [[x, y], ...]}]}], seams: [{a: [panel, edge], b: [panel, edge]}], front?: [panel], band?: [[panel, edge]]}";
const PATTERN_HINT: &str =
    "points in metres; each edge starts where the last ended; outlines counter-clockwise seen from outside";

impl Session {
    #[inline(never)]
    pub(super) fn garment_cmd(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        cmd: &Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::Garment {
            kind,
            name,
            form,
            arms,
            ..
        } = cmd
        else {
            unreachable!("garment_cmd takes a garment command")
        };
        let base = match kind {
            GarmentKindArg::Tshirt => "tshirt",
            GarmentKindArg::DressForm => "dress_form",
            GarmentKindArg::Cap => "cap",
        };
        let name = match name {
            Some(n) => {
                self.check_new_name(n)?;
                n.clone()
            }
            None => self.unique_name(base),
        };
        let mut warning = Vec::new();
        let mut cap_warnings = Vec::new();
        let (mesh, info, tags) = match kind {
            GarmentKindArg::DressForm => {
                if form.is_some() || tshirt_fields_set(cmd) || cap_fields_set(cmd) {
                    return Err(CommandError::invalid(
                        "kind",
                        "dress_form takes only name and arms: the T-shirt sizes, fit and form are for kind tshirt, the cap sizes and pattern for kind cap",
                    ));
                }
                let (pos, tris) = if arms.unwrap_or(true) {
                    dress_form_with_arms(48)
                } else {
                    dress_form(48)
                };
                let idx: Vec<u32> = tris.iter().flatten().copied().collect();
                let mesh =
                    Mesh::from_triangles(&pos, &idx).map_err(|e| CommandError::OpFailed {
                        op: "garment".into(),
                        reason: e.to_string(),
                    })?;
                (mesh, None, Vec::new())
            }
            GarmentKindArg::Cap => {
                if form.is_some() || arms.is_some() || tshirt_size_fields_set(cmd) {
                    return Err(CommandError::invalid(
                        "kind",
                        "cap takes name, target_vertices, circumference, crown_height, panel_count, seam_allowance, structured, pattern, strict_seams and band_shape: form, fit and the T-shirt sizes are for kind tshirt, arms for kind dress_form",
                    ));
                }
                let (mesh, info, tags, warnings) = self.make_cap(cmd)?;
                cap_warnings = warnings;
                (mesh, Some(info), tags)
            }
            GarmentKindArg::Tshirt => {
                if arms.is_some() {
                    return Err(CommandError::invalid(
                        "arms",
                        "arms is for kind dress_form: a tshirt fits its form's arms, if it has any",
                    ));
                }
                if cap_fields_set(cmd) {
                    return Err(CommandError::invalid(
                        "kind",
                        "the cap sizes and pattern are for kind cap",
                    ));
                }
                let p = tshirt_params(cmd)?;
                let form_mesh = match form {
                    Some(f) => {
                        let i = self.require(f)?;
                        let m = self.objects[i].evaluated();
                        let pos = m.positions().to_vec();
                        let tris = m.to_triangles();
                        Some((pos, tris))
                    }
                    None => None,
                };
                let g = tshirt(&p, form_mesh.as_ref().map(|(a, b)| (&a[..], &b[..])))
                    .map_err(garment_error)?;
                let idx: Vec<u32> = g.triangles.iter().flatten().copied().collect();
                let mut mesh = Mesh::from_triangles(&g.positions, &idx).map_err(|e| {
                    CommandError::OpFailed {
                        op: "garment".into(),
                        reason: e.to_string(),
                    }
                })?;
                if mesh.vertex_slots() != g.positions.len() || mesh.num_faces() != g.triangles.len()
                {
                    return Err(CommandError::OpFailed {
                        op: "garment".into(),
                        reason: "the sewn garment is not manifold (a bug)".into(),
                    });
                }
                // Pattern coordinates (metres) as corner UVs: continuous in
                // each panel, broken at the seams.
                set_corner_uvs(&mut mesh, &g.triangles, &g.render.triangles, &g.render.uv);
                // Tags: panels, and the faces along the pinned shoulder seams.
                let pins: std::collections::HashSet<u32> = g.pins.iter().copied().collect();
                let mut tags: Vec<String> = Vec::new();
                for (tag, panels) in [("front", &[0u16][..]), ("back", &[1]), ("sleeves", &[2, 3])]
                {
                    let faces: Vec<u32> = (0..g.triangles.len() as u32)
                        .filter(|&f| panels.contains(&g.sewn.triangle_panel[f as usize]))
                        .collect();
                    tags::set(&mut mesh, &faces, tag, true);
                    tags.push(tag.to_string());
                }
                let shoulder: Vec<u32> = (0..g.triangles.len() as u32)
                    .filter(|&f| {
                        g.triangles[f as usize]
                            .iter()
                            .filter(|v| pins.contains(v))
                            .count()
                            >= 2
                    })
                    .collect();
                tags::set(&mut mesh, &shoulder, "shoulders", true);
                tags.push("shoulders".into());
                let info = GarmentInfo {
                    kind: base.into(),
                    vertices: g.positions.len(),
                    triangles: g.triangles.len(),
                    pins: g.pins.clone(),
                    spacing: g.spacing,
                    p95_strain: g.p95_strain,
                    max_strain: g.max_strain,
                    panels: g.pattern.panels.iter().map(|p| p.name.clone()).collect(),
                    waist_inset: g.waist_inset,
                    crossings: g.crossings,
                    crossings_complete: g.crossings_complete,
                    neck_stretch: g.neck_stretch,
                    edges: Default::default(),
                    cap: None,
                };
                warning = g.warnings();
                (mesh, Some(info), tags)
            }
        };
        self.insert_object(tx, name.clone(), mesh, None);
        let new = self.objects.len() - 1;
        let mut res = self.base_result(op, new);
        res.created_objects = vec![name.clone()];
        res.changed_objects = vec![name];
        res.new_tags = tags;
        res.garment = info;
        res.warnings.extend(warning);
        res.warnings.extend(cap_warnings);
        Ok(res)
    }
}

impl Session {
    /// The `cap` kind: the drafted or custom pattern sewn, shaped on the head form and
    /// measured; tags front (the front panels), crown (the others) and
    /// band (faces on the band: pin it, or bind its front to a bill).
    fn make_cap(&self, cmd: &Command) -> Result<(Mesh, GarmentInfo, Vec<String>, Vec<String>), CommandError> {
        let Command::Garment { pattern, strict_seams, band_shape, .. } = cmd else {
            unreachable!("make_cap takes a garment command")
        };
        let p = cap_params(cmd)?;
        let shape = match band_shape {
            Some(v) => band_shape_arg(v)?,
            None => BandShape::Round,
        };
        let c = match pattern {
            Some(v) => {
                if matches!(cmd, Command::Garment { panel_count: Some(_), .. } | Command::Garment { circumference: Some(_), .. } | Command::Garment { crown_height: Some(_), .. }) {
                    return Err(CommandError::invalid(
                        "pattern",
                        "a custom pattern sets its own sizes: leave out panel_count, circumference and crown_height",
                    ));
                }
                let pat = cap_pattern_arg(v, p.seam_allowance)?;
                pat.check_seams(strict_seams.unwrap_or(false)).map_err(pattern_error)?;
                cap_from_pattern_on(&pat, p.structured, p.target_vertices, &shape).map_err(pattern_error)?
            }
            None => cap_from_pattern_on(&cap_pattern(&p).map_err(garment_error)?, p.structured, p.target_vertices, &shape).map_err(garment_error)?,
        };
        let idx: Vec<u32> = c.triangles.iter().flatten().copied().collect();
        let mut mesh = Mesh::from_triangles(&c.positions, &idx).map_err(|e| CommandError::OpFailed {
            op: "garment".into(),
            reason: e.to_string(),
        })?;
        if mesh.vertex_slots() != c.positions.len() || mesh.num_faces() != c.triangles.len() {
            return Err(CommandError::OpFailed {
                op: "garment".into(),
                reason: "the sewn cap is not manifold (a bug)".into(),
            });
        }
        set_corner_uvs(&mut mesh, &c.triangles, &c.render.triangles, &c.render.uv);
        let front: Vec<u32> = (0..c.triangles.len() as u32)
            .filter(|&f| c.pattern.front[c.sewn.triangle_panel[f as usize] as usize])
            .collect();
        let crown: Vec<u32> = (0..c.triangles.len() as u32)
            .filter(|&f| !c.pattern.front[c.sewn.triangle_panel[f as usize] as usize])
            .collect();
        let on_band: std::collections::HashSet<u32> = c.band.iter().copied().collect();
        let band: Vec<u32> = (0..c.triangles.len() as u32)
            .filter(|&f| c.triangles[f as usize].iter().filter(|v| on_band.contains(v)).count() >= 2)
            .collect();
        let mut tags = Vec::new();
        for (tag, faces) in [("front", &front), ("crown", &crown), ("band", &band)] {
            if !faces.is_empty() {
                tags::set(&mut mesh, faces, tag, true);
                tags.push(tag.to_string());
            }
        }
        // A tag per panel (`panel:<name>`), for per-panel regions in
        // cloth_simulate.
        let mut warnings = c.warnings.clone();
        let names: Vec<&str> = c.pattern.panels.iter().map(|p| p.name.as_str()).collect();
        tag_panels(&mut mesh, &names, &c.sewn.triangle_panel, &mut tags, &mut warnings);
        // Every pattern edge's welded vertices, start to end.
        let edges: std::collections::BTreeMap<String, Vec<u32>> = c
            .pattern
            .panels
            .iter()
            .enumerate()
            .flat_map(|(pi, p)| {
                let sw = &c.sewn;
                p.edges.iter().enumerate().map(move |(ei, e)| {
                    (format!("{}.{}", p.name, e.name), sw.edge_points[pi][ei].iter().map(|&l| sw.panel_vertex[pi][l as usize]).collect())
                })
            })
            .collect();
        let m = &c.measure;
        let mut pins = c.band.clone();
        pins.sort_unstable();
        let info = GarmentInfo {
            kind: "cap".into(),
            vertices: c.positions.len(),
            triangles: c.triangles.len(),
            pins,
            spacing: c.sewn.spacing as f32,
            p95_strain: m.p95_strain,
            max_strain: m.max_strain,
            panels: c.pattern.panels.iter().map(|p| p.name.clone()).collect(),
            waist_inset: 0.0,
            // T-shirt fields (like waist_inset): the cap does not check
            // its own crossings or have a neckline.
            crossings: 0,
            crossings_complete: true,
            neck_stretch: 0.0,
            edges,
            cap: Some(CapInfo {
                pattern_circumference: m.pattern_circumference,
                circumference: m.circumference,
                band_stretch: m.circumference / m.pattern_circumference - 1.0,
                seam_stretch: m
                    .seams
                    .iter()
                    .filter(|s| 0.5 * (s.flat_a + s.flat_b) > 1e-9)
                    .map(|s| s.sewn / (0.5 * (s.flat_a + s.flat_b)) - 1.0)
                    .filter(|e| e.is_finite())
                    .fold(0.0f32, |w, e| if e.abs() > w.abs() { e } else { w }),
                block_height: m.block_height,
                crown_height: m.crown_height,
                band_radius: c.band_radius,
                band_scale: band_shape.is_some().then_some(c.band_scale),
                seams: m
                    .seams
                    .iter()
                    .map(|s| CapSeamInfo { name: s.name.clone(), flat_a: s.flat_a, flat_b: s.flat_b, sewn: s.sewn })
                    .collect(),
                ripple_rms: m.ripple_rms,
                ripple_max: m.ripple_max,
                ripple_sign_changes: m.ripple_sign_changes,
                head_top: m.head_top,
                stand_off: m.stand_off.clone(),
                head_gap_mean: m.head_gap_mean,
                head_gap_max: m.head_gap_max,
                head_contact: m.head_contact,
                back_head_contact: m.back_head_contact,
                p95_compression: m.p95_compression,
                seam_turn_max: m.seam_turn_max,
                roughness_seam: m.roughness_seam,
                roughness_off_seam: m.roughness_off_seam,
                cut_lines: c
                    .pattern
                    .cut_lines()
                    .iter()
                    .map(|l| l.iter().map(|q| [q[0] as f32, q[1] as f32]).collect())
                    .collect(),
            }),
        };
        Ok((mesh, info, tags, warnings))
    }
}

/// Tags each panel's faces `panel:<name>` (faces in mesh order, face `f`
/// on panel `triangle_panel[f]`) and adds the tags to `tags`; past
/// [`MAX_PANEL_TAGS`] panels it tags none and warns.
fn tag_panels(mesh: &mut Mesh, names: &[&str], triangle_panel: &[u16], tags: &mut Vec<String>, warnings: &mut Vec<String>) {
    if names.len() > MAX_PANEL_TAGS {
        warnings.push(format!("{} panels: no panel:<name> tags (at most {MAX_PANEL_TAGS})", names.len()));
        return;
    }
    let mut faces = vec![Vec::new(); names.len()];
    for (f, &pi) in triangle_panel.iter().enumerate() {
        if let Some(v) = faces.get_mut(pi as usize) {
            v.push(f as u32);
        }
    }
    for (name, faces) in names.iter().zip(&faces) {
        if !faces.is_empty() {
            let tag = format!("panel:{name}");
            tags::set(mesh, faces, &tag, true);
            tags.push(tag);
        }
    }
}

#[cfg(test)]
#[test]
fn more_panels_than_tags_warns_and_tags_none() {
    let mut mesh = Mesh::grid(6, 6, 1.0, 1.0);
    let nf = mesh.num_faces();
    let tp: Vec<u16> = (0..nf as u16).map(|f| f % 33).collect();
    let names: Vec<String> = (0..33).map(|i| format!("p{i}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (mut tags, mut warnings) = (Vec::new(), Vec::new());
    tag_panels(&mut mesh, &names, &tp, &mut tags, &mut warnings);
    assert!(tags.is_empty(), "{tags:?}");
    assert!(warnings.len() == 1 && warnings[0].contains("33 panels"), "{warnings:?}");
    // 32: every panel tagged.
    tag_panels(&mut mesh, &names[..32], &tp, &mut tags, &mut warnings);
    assert_eq!(tags.len(), 32, "{tags:?}");
    assert_eq!(warnings.len(), 1);
}

/// Most panels a cap tags one by one (`panel:<name>`; an object carries at
/// most `tags::MAX_USER_TAGS` user tags).
const MAX_PANEL_TAGS: usize = 32;

/// True if any cap field is given.
fn cap_fields_set(cmd: &Command) -> bool {
    let Command::Garment {
        circumference,
        crown_height,
        panel_count,
        seam_allowance,
        structured,
        pattern,
        strict_seams,
        band_shape,
        ..
    } = cmd
    else {
        return false;
    };
    strict_seams.is_some()
        || band_shape.is_some()
        || circumference.is_some()
        || crown_height.is_some()
        || panel_count.is_some()
        || seam_allowance.is_some()
        || structured.is_some()
        || pattern.is_some()
}

/// Sets `mesh`'s corner UVs (`uv0`, one per half-edge slot) from per-triangle
/// corners: face `i` (made by `Mesh::from_triangles` from `tris`, in order)
/// takes, at its corner on vertex `tris[i][k]`, `uv[render[i][k]]`.
/// Boundary half-edges keep [0, 0].
pub(super) fn set_corner_uvs(mesh: &mut Mesh, tris: &[[u32; 3]], render: &[[u32; 3]], uv: &[[f32; 2]]) {
    let mut layer = vec![[0.0f32; 2]; mesh.halfedge_slots()];
    for (i, f) in mesh.faces().enumerate() {
        for h in mesh.face_halfedges(f) {
            let v = mesh.from_vertex(h).raw();
            if let Some(k) = tris[i].iter().position(|&u| u == v) {
                layer[h.index()] = uv[render[i][k] as usize];
            }
        }
    }
    let ok = mesh.set_attr(AttrDomain::Corner, UV0, AttrData::Vec2(layer)).is_ok();
    debug_assert!(ok, "one UV per half-edge slot");
}

/// True if any T-shirt size field is given.
fn tshirt_fields_set(cmd: &Command) -> bool {
    matches!(cmd, Command::Garment { target_vertices: Some(_), .. }) || tshirt_size_fields_set(cmd)
}

/// True if any T-shirt size field but target_vertices is given.
fn tshirt_size_fields_set(cmd: &Command) -> bool {
    let Command::Garment {
        chest,
        length,
        sleeve_length,
        cuff,
        neck_width,
        neck_depth,
        back_neck_depth,
        shoulder_width,
        shoulder_drop,
        armhole_depth,
        cap_height,
        fit,
        ..
    } = cmd
    else {
        return false;
    };
    fit.is_some()
        || [
            chest,
            length,
            sleeve_length,
            cuff,
            neck_width,
            neck_depth,
            back_neck_depth,
            shoulder_width,
            shoulder_drop,
            armhole_depth,
            cap_height,
        ]
        .iter()
        .any(|v| v.is_some())
}
