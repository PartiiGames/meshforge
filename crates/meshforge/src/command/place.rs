//! Placement commands (`place`, `ground`, `distribute`) and the read-only
//! `clearance` query. Placement moves whole objects (their cage; the
//! modifier stack follows) by a translation computed from the evaluated
//! meshes, so agents never do bounding-box arithmetic themselves.

use super::spatial::{self, Geo};
use super::types::*;
use super::{Saved, Session};
use crate::math::Aabb;
use std::collections::BTreeMap;

const AXES: [char; 3] = ['x', 'y', 'z'];

fn finite(field: &str, v: &[f32]) -> Result<(), CommandError> {
    if v.iter().all(|x| x.is_finite()) {
        Ok(())
    } else {
        Err(CommandError::invalid(field, "must be finite numbers"))
    }
}

fn r4(v: [f32; 3]) -> String {
    format!("[{:.4}, {:.4}, {:.4}]", v[0], v[1], v[2])
}

impl Session {
    /// The evaluated mesh of object `idx` as a [`Geo`]; `field` names the
    /// argument in the error for an object without faces.
    fn geo(&self, idx: usize, field: &str) -> Result<Geo, CommandError> {
        let o = &self.objects[idx];
        Geo::new(&o.evaluated()).ok_or_else(|| {
            CommandError::invalid_with(
                field,
                format!("object '{}' has no faces", o.name),
                "an object with faces",
                "create_primitive or import geometry first",
            )
        })
    }

    /// Translates whole objects (recorded for undo). Returns warnings for
    /// objects whose modifier stack did not follow the cage exactly (a
    /// mirror modifier mirrors about the origin, so it moves differently).
    fn translate_objects(&mut self, tx: &mut Vec<Saved>, moves: &[(usize, [f32; 3])]) -> Vec<String> {
        let mut warnings = Vec::new();
        for &(idx, t) in moves {
            if t == [0.0; 3] {
                continue;
            }
            let before = (!self.objects[idx].modifiers.is_empty())
                .then(|| self.objects[idx].evaluated().bounding_box())
                .flatten();
            self.save_positions(tx, idx);
            let o = &mut self.objects[idx];
            let live: Vec<u32> = o.mesh.vertices().map(|v| v.raw()).collect();
            let pos = o.mesh.positions_mut();
            for v in live {
                let p = &mut pos[v as usize];
                for k in 0..3 {
                    p[k] += t[k];
                }
            }
            if let (Some(b0), Some(b1)) = (before, self.objects[idx].evaluated().bounding_box()) {
                let tol = 1e-4 * (1.0 + crate::math::length(b0.size()));
                if (0..3).any(|k| (b1.min[k] - b0.min[k] - t[k]).abs() > tol) {
                    warnings.push(format!(
                        "'{}' has a modifier that depends on position (e.g. mirror, which mirrors about the origin), so its evaluated mesh did not move by exactly {}; apply_modifier first if the placement must be exact",
                        self.objects[idx].name,
                        r4(t)
                    ));
                }
            }
        }
        warnings
    }

    fn moved_result(
        &self,
        op: &str,
        idx: usize,
        moves: &[(usize, [f32; 3])],
        contact: Option<[f32; 3]>,
        mut warnings: Vec<String>,
    ) -> CommandResult {
        let mut res = self.base_result(op, idx);
        let mut moved = BTreeMap::new();
        for &(i, t) in moves {
            let n = self.objects[i].name.clone();
            if t != [0.0; 3] {
                res.changed_objects.push(n.clone());
            }
            moved.insert(n, t);
        }
        if moves.iter().all(|&(_, t)| t == [0.0; 3]) {
            warnings.push(format!("{op}: already in place; nothing moved"));
        }
        res.placement = Some(PlacementInfo { moved, contact });
        res.warnings = warnings;
        res
    }

    pub(super) fn place(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::Place {
            object,
            target,
            mode,
            side,
            at,
            center,
            surface,
            gap,
            axes,
            anchor,
            offset,
        } = cmd
        else {
            unreachable!("place() takes a place command")
        };
        let ia = self.require(&object)?;
        let ib = self.require(&target)?;
        if ia == ib {
            return Err(CommandError::invalid_with(
                "target",
                format!("is the object being placed ('{object}')"),
                "another object",
                "name the object to place it on, against or in",
            ));
        }
        // Fields that do not apply to the mode are errors, not ignored.
        let contact_mode = matches!(mode, PlaceMode::On | PlaceMode::Against);
        let mode_name = match mode {
            PlaceMode::On => "on",
            PlaceMode::Against => "against",
            PlaceMode::Inside => "inside",
            PlaceMode::Align => "align",
        };
        let given: [(&str, bool, bool); 7] = [
            ("side", side.is_some(), mode == PlaceMode::Against),
            ("at", at.is_some(), mode == PlaceMode::On),
            ("center", center.is_some(), contact_mode),
            ("surface", surface.is_some(), contact_mode),
            ("gap", gap.is_some(), contact_mode),
            ("axes", axes.is_some(), mode == PlaceMode::Align),
            ("anchor", anchor.is_some(), mode == PlaceMode::Align),
        ];
        for (f, is, ok) in given {
            if is && !ok {
                let hint = match (f, mode) {
                    ("side", PlaceMode::On) => "mode on always rests on top (side +y); use mode against for other sides".to_string(),
                    ("at", _) => "at is for mode on; with against, center or offset positions across the contact axis".into(),
                    _ => format!("remove '{f}' (mode {mode_name} takes: {})", match mode {
                        PlaceMode::On => "at, center, surface, gap, offset",
                        PlaceMode::Against => "side, center, surface, gap, offset",
                        PlaceMode::Inside => "offset",
                        PlaceMode::Align => "axes, anchor, offset",
                    }),
                };
                return Err(CommandError::invalid_with(
                    f,
                    format!("does not apply to mode {mode_name}"),
                    "omit it",
                    hint,
                ));
            }
        }
        let gap = gap.unwrap_or(0.0);
        finite("gap", &[gap])?;
        let offset = offset.unwrap_or([0.0; 3]);
        finite("offset", &offset)?;
        if let Some(a) = at {
            finite("at", &a)?;
        }
        let ga = self.geo(ia, "object")?;
        let gb = self.geo(ib, "target")?;
        let (ab, bb): (Aabb, Aabb) = (ga.bbox, gb.bbox);
        let (ac, bc) = (ab.center(), bb.center());
        let mut t = [0.0f32; 3];
        let mut contact = None;
        let mut warnings = Vec::new();
        match mode {
            PlaceMode::On | PlaceMode::Against => {
                let (k, s) = match (mode, side) {
                    (PlaceMode::On, _) => (1, 1.0),
                    (_, Some(sd)) => sd.axis_sign(),
                    (_, None) => {
                        return Err(CommandError::invalid_with(
                            "side",
                            "is required for mode against",
                            "\"+x\", \"-x\", \"+y\", \"-y\", \"+z\", \"-z\"",
                            format!("give the side of '{target}' to touch, e.g. \"side\":\"-y\" puts '{object}' under it"),
                        ))
                    }
                };
                let center = center.unwrap_or(true);
                for c in (0..3).filter(|&c| c != k) {
                    let want = match at {
                        Some(a) => a[if c == 0 { 0 } else { 1 }],
                        None if center => bc[c],
                        None => ac[c],
                    };
                    t[c] = want - ac[c];
                }
                match surface.unwrap_or(PlaceSurface::Mesh) {
                    PlaceSurface::Bbox => {
                        t[k] = if s > 0.0 {
                            bb.max[k] + gap - ab.min[k]
                        } else {
                            bb.min[k] - gap - ab.max[k]
                        };
                    }
                    PlaceSurface::Mesh => {
                        // Start clear of the target on its `side`, then move
                        // straight towards it until the surfaces touch.
                        let margin = 1e-3 * (ga.diag() + gb.diag()) + 1e-6;
                        t[k] = if s > 0.0 {
                            bb.max[k] + margin - ab.min[k]
                        } else {
                            bb.min[k] - margin - ab.max[k]
                        };
                        let mut d = [0.0f32; 3];
                        d[k] = -s;
                        let reach = ab.size()[k] + bb.size()[k] + 2.0 * margin;
                        match spatial::sweep(&ga, t, &gb, d, reach * 1.001) {
                            Some((tt, p)) => {
                                t[k] -= s * tt;
                                contact = Some(p);
                            }
                            None => {
                                let (c1, c2) = match k {
                                    0 => (1, 2),
                                    1 => (0, 2),
                                    _ => (0, 1),
                                };
                                let field = if at.is_some() { "at" } else { "center" };
                                return Err(CommandError::invalid_with(
                                    field,
                                    format!(
                                        "'{object}' moved towards '{target}' along {} never touches it: at {} = {:.4}, {} = {:.4} it misses every part of '{target}'",
                                        if s > 0.0 { format!("-{}", AXES[k]) } else { format!("+{}", AXES[k]) },
                                        AXES[c1], ac[c1] + t[c1], AXES[c2], ac[c2] + t[c2]
                                    ),
                                    format!(
                                        "{} within {:.4}..{:.4} and {} within {:.4}..{:.4} ('{target}''s extent)",
                                        AXES[c1], bb.min[c1], bb.max[c1], AXES[c2], bb.min[c2], bb.max[c2]
                                    ),
                                    "move it over the target (at, or center true), or use \"surface\":\"bbox\" to touch the bounding box",
                                ));
                            }
                        }
                        t[k] += s * gap;
                    }
                }
            }
            PlaceMode::Inside => {
                for k in 0..3 {
                    t[k] = bc[k] - ac[k];
                }
                let (sa, sb) = (ab.size(), bb.size());
                let big: Vec<char> = (0..3).filter(|&k| sa[k] > sb[k]).map(|k| AXES[k]).collect();
                if !big.is_empty() {
                    warnings.push(format!(
                        "'{object}' is larger than '{target}' along {}; it is centred but sticks out",
                        big.iter().collect::<String>()
                    ));
                }
            }
            PlaceMode::Align => {
                let Some(axes) = axes else {
                    return Err(CommandError::invalid_with(
                        "axes",
                        "is required for mode align",
                        "letters of \"xyz\", e.g. \"xz\"",
                        "name the axes to align, e.g. \"axes\":\"xz\" lines up the centres seen from above",
                    ));
                };
                let mut ks = Vec::new();
                for ch in axes.chars() {
                    let k = AXES.iter().position(|&a| a == ch.to_ascii_lowercase());
                    match k {
                        Some(k) if !ks.contains(&k) => ks.push(k),
                        _ => {
                            return Err(CommandError::invalid_with(
                                "axes",
                                format!("'{axes}' is not a set of distinct axes"),
                                "letters of \"xyz\", e.g. \"xz\"",
                                "",
                            ))
                        }
                    }
                }
                if ks.is_empty() {
                    return Err(CommandError::invalid_with(
                        "axes",
                        "is empty",
                        "letters of \"xyz\", e.g. \"xz\"",
                        "",
                    ));
                }
                let pick = |b: &Aabb, k: usize| match anchor.unwrap_or(Anchor::Center) {
                    Anchor::Min => b.min[k],
                    Anchor::Center => b.center()[k],
                    Anchor::Max => b.max[k],
                };
                for k in ks {
                    t[k] = pick(&bb, k) - pick(&ab, k);
                }
            }
        }
        for k in 0..3 {
            t[k] += offset[k];
        }
        let moves = [(ia, t)];
        warnings.extend(self.translate_objects(tx, &moves));
        Ok(self.moved_result(op, ia, &moves, contact, warnings))
    }

    /// Unique objects for a multi-object command (`field` names the list).
    fn require_all(&self, field: &str, names: &[String]) -> Result<Vec<usize>, CommandError> {
        let mut out = Vec::with_capacity(names.len());
        for n in names {
            let i = self.require(n)?;
            if out.contains(&i) {
                return Err(CommandError::invalid_with(
                    field,
                    format!("names '{n}' twice"),
                    "distinct object names",
                    "list each object once",
                ));
            }
            out.push(i);
        }
        Ok(out)
    }

    pub(super) fn ground(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        group: Option<Vec<String>>,
    ) -> Result<CommandResult, CommandError> {
        let mut names = vec![object];
        names.extend(group.unwrap_or_default());
        let idxs = self.require_all("group", &names)?;
        let mut low = f32::INFINITY;
        for &i in &idxs {
            if let Some(b) = self.objects[i].evaluated().bounding_box() {
                low = low.min(b.min[1]);
            }
        }
        if !low.is_finite() {
            return Err(CommandError::invalid_with(
                "object",
                "has no geometry",
                "an object with vertices",
                "create_primitive or import geometry first",
            ));
        }
        let moves: Vec<(usize, [f32; 3])> = idxs.iter().map(|&i| (i, [0.0, -low, 0.0])).collect();
        let warnings = self.translate_objects(tx, &moves);
        Ok(self.moved_result(op, idxs[0], &moves, None, warnings))
    }

    pub(super) fn distribute(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        objects: Vec<String>,
        axis: Axis,
        gap: Option<f32>,
        step: Option<f32>,
        between: Option<[f32; 2]>,
    ) -> Result<CommandResult, CommandError> {
        if objects.len() < 2 {
            return Err(CommandError::invalid_with(
                "objects",
                format!("has {} object(s)", objects.len()),
                "at least 2",
                "list the objects to space out, in order",
            ));
        }
        let idxs = self.require_all("objects", &objects)?;
        let given = [gap.is_some(), step.is_some(), between.is_some()];
        if given.iter().filter(|&&g| g).count() != 1 {
            return Err(CommandError::invalid_with(
                "gap",
                "give exactly one of gap, step, between",
                "one of gap, step, between",
                "gap = space between boxes, step = centre to centre, between = [first centre, last centre]",
            ));
        }
        finite("gap", &[gap.unwrap_or(0.0)])?;
        finite("step", &[step.unwrap_or(0.0)])?;
        finite("between", &between.unwrap_or([0.0; 2]))?;
        let k = match axis {
            Axis::X => 0,
            Axis::Y => 1,
            Axis::Z => 2,
        };
        let mut boxes = Vec::with_capacity(idxs.len());
        for (&i, n) in idxs.iter().zip(&objects) {
            let b = self.objects[i].evaluated().bounding_box().ok_or_else(|| {
                CommandError::invalid_with(
                    "objects",
                    format!("object '{n}' has no geometry"),
                    "objects with vertices",
                    "",
                )
            })?;
            boxes.push(b);
        }
        let n = boxes.len();
        let mut moves = Vec::with_capacity(n);
        let mut prev_max = boxes[0].max[k];
        let c0 = boxes[0].center()[k];
        for (j, (&i, b)) in idxs.iter().zip(&boxes).enumerate() {
            let shift = if let Some(g) = gap {
                if j == 0 {
                    0.0
                } else {
                    let s = prev_max + g - b.min[k];
                    prev_max = b.max[k] + s;
                    s
                }
            } else if let Some(st) = step {
                c0 + st * j as f32 - b.center()[k]
            } else {
                let [a, z] = between.expect("checked one is given");
                a + (z - a) * j as f32 / (n - 1) as f32 - b.center()[k]
            };
            let mut t = [0.0; 3];
            t[k] = shift;
            moves.push((i, t));
        }
        let warnings = self.translate_objects(tx, &moves);
        let mut res = self.moved_result(op, idxs[0], &moves, None, warnings);
        res.object = None;
        res.counts = None;
        res.selection = None;
        res.stats = None;
        Ok(res)
    }

    pub(super) fn clearance(
        &self,
        op: &str,
        object: String,
        with: String,
        epsilon: Option<f32>,
    ) -> Result<CommandResult, CommandError> {
        let ia = self.require(&object)?;
        let ib = self.require(&with)?;
        if ia == ib {
            return Err(CommandError::invalid_with(
                "with",
                format!("is the same object as object ('{object}')"),
                "another object",
                "query validate reports overlaps inside one object",
            ));
        }
        let eps = super::positive("epsilon", epsilon, 1e-4)?;
        let ga = self.geo(ia, "object")?;
        let gb = self.geo(ib, "with")?;
        let info = clearance_info(&ga, &gb, eps);
        Ok(CommandResult {
            op: op.into(),
            object: Some(object),
            clearance: Some(info),
            ..Default::default()
        })
    }
}

impl Session {
    pub(super) fn section(
        &self,
        op: &str,
        object: String,
        plane: PlaneArg,
        max_points: Option<usize>,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&object)?;
        let plane_hint = "give {\"axis\":\"y\",\"offset\":0.5} or {\"normal\":[0,1,0],\"point\":[0,0.5,0]}";
        let (point, normal) = match (plane.axis, plane.normal) {
            (Some(a), None) => {
                if plane.point.is_some() {
                    return Err(CommandError::invalid_with("plane.point", "goes with normal, not axis", "omit it", plane_hint));
                }
                let off = plane.offset.unwrap_or(0.0);
                finite("plane.offset", &[off])?;
                let k = match a {
                    Axis::X => 0,
                    Axis::Y => 1,
                    Axis::Z => 2,
                };
                let mut p = [0.0f32; 3];
                let mut n = [0.0f32; 3];
                p[k] = off;
                n[k] = 1.0;
                (p, n)
            }
            (None, Some(n)) => {
                if plane.offset.is_some() {
                    return Err(CommandError::invalid_with("plane.offset", "goes with axis, not normal", "omit it", plane_hint));
                }
                finite("plane.normal", &n)?;
                let l = crate::math::length(n);
                if l <= 1e-12 {
                    return Err(CommandError::invalid_with("plane.normal", "has zero length", "a non-zero vector", plane_hint));
                }
                let p = plane.point.unwrap_or([0.0; 3]);
                finite("plane.point", &p)?;
                (p, n.map(|x| x / l))
            }
            _ => {
                return Err(CommandError::invalid_with(
                    "plane",
                    "give exactly one of axis or normal",
                    "axis (+ offset) or normal (+ point)",
                    plane_hint,
                ))
            }
        };
        let limit = max_points.unwrap_or(512).max(1);
        let ev = self.objects[idx].evaluated();
        let mut lines = spatial::section(&ev, point, normal);
        lines.sort_by(|a, b| b.length.total_cmp(&a.length));
        let total: usize = lines.iter().map(|l| l.points.len()).sum();
        let stride = total.div_ceil(limit).max(1);
        let mut info = SectionInfo {
            point,
            normal,
            ..Default::default()
        };
        let closed_mesh = ev.boundary_loops().is_empty();
        for l in lines {
            if l.closed {
                info.closed_count += 1;
                info.area += l.signed_area;
            } else {
                info.open_count += 1;
            }
            let n = l.points.len();
            let pts: Vec<[f32; 3]> = if stride > 1 {
                l.points.iter().step_by(stride).copied().collect()
            } else {
                l.points
            };
            info.polylines.push(SectionPolyline {
                closed: l.closed,
                area: l.closed.then_some(l.signed_area.abs()),
                hole: l.closed && closed_mesh && l.signed_area < 0.0,
                length: l.length,
                point_count: n,
                simplified: pts.len() < n,
                points: pts,
            });
        }
        let mut res = CommandResult {
            op: op.into(),
            object: Some(object),
            section: Some(info),
            ..Default::default()
        };
        if res.section.as_ref().is_some_and(|s| s.polylines.is_empty()) {
            let b = ev.bounding_box();
            res.warnings.push(match b {
                Some(b) => format!(
                    "the plane misses the object (its box is {} to {}); move the plane inside it",
                    r4(b.min),
                    r4(b.max)
                ),
                None => "the object has no geometry".into(),
            });
        }
        Ok(res)
    }

    pub(super) fn contacts(
        &self,
        op: &str,
        objects: Option<Vec<String>>,
        epsilon: Option<f32>,
        ground: bool,
    ) -> Result<CommandResult, CommandError> {
        let names: Vec<String> = match objects {
            Some(n) => n,
            None => self.objects.iter().map(|o| o.name.clone()).collect(),
        };
        let idxs = self.require_all("objects", &names)?;
        let eps = super::positive("epsilon", epsilon, 1e-4)?;
        let geos: Vec<Option<Geo>> = idxs.iter().map(|&i| Geo::new(&self.objects[i].evaluated())).collect();
        let mut info = ContactsInfo::default();
        let mut touched = vec![false; idxs.len()];
        for i in 0..idxs.len() {
            for j in i + 1..idxs.len() {
                let (Some(a), Some(b)) = (&geos[i], &geos[j]) else {
                    continue;
                };
                let apart = (0..3).any(|k| {
                    a.bbox.min[k] > b.bbox.max[k] + eps || b.bbox.min[k] > a.bbox.max[k] + eps
                });
                if apart {
                    continue;
                }
                let c = clearance_info(a, b, eps);
                if c.overlap || c.touching {
                    touched[i] = true;
                    touched[j] = true;
                    info.pairs.push(ContactPair {
                        a: names[i].clone(),
                        b: names[j].clone(),
                        kind: if c.overlap { "overlapping" } else { "touching" }.into(),
                        depth: c.depth,
                        separate_by: c.separate_by,
                    });
                }
            }
        }
        if ground {
            let (mut on, mut below) = (Vec::new(), Vec::new());
            for (i, g) in geos.iter().enumerate() {
                let Some(g) = g else { continue };
                let y = g.bbox.min[1];
                if y < -eps {
                    below.push(names[i].clone());
                    touched[i] = true;
                } else if y <= eps {
                    on.push(names[i].clone());
                    touched[i] = true;
                }
            }
            info.grounded = Some(on);
            info.below_ground = Some(below);
        }
        info.isolated = names
            .iter()
            .zip(&touched)
            .filter(|(_, &t)| !t)
            .map(|(n, _)| n.clone())
            .collect();
        Ok(CommandResult {
            op: op.into(),
            contacts: Some(info),
            ..Default::default()
        })
    }
}

/// Clearance between two meshes (see [`ClearanceInfo`]).
pub(crate) fn clearance_info(a: &Geo, b: &Geo, eps: f32) -> ClearanceInfo {
    let (dist, pa, pb) = spatial::closest(a, b);
    let cross = spatial::crossing(a, b, eps);
    // Touching surfaces may also overlap (coplanar faces hide crossings
    // from the edge test), so anything within eps gets the push-out test.
    let contained = cross.is_none()
        && dist > eps
        && (spatial::inside(b, a.bbox_point()) || spatial::inside(a, b.bbox_point()));
    if cross.is_some() || contained || dist <= eps {
        if let Some((depth, dir)) = spatial::penetration(a, b) {
            if depth > eps {
                return ClearanceInfo {
                    distance: 0.0,
                    touching: false,
                    overlap: true,
                    depth: Some(depth),
                    separate_by: Some(dir.map(|x| x * depth)),
                    crossing_point: cross,
                    ..Default::default()
                };
            }
        }
        return ClearanceInfo {
            distance: 0.0,
            touching: true,
            point_a: Some(pa),
            point_b: Some(pb),
            ..Default::default()
        };
    }
    ClearanceInfo {
        distance: if dist <= eps { 0.0 } else { dist },
        touching: dist <= eps,
        overlap: false,
        point_a: Some(pa),
        point_b: Some(pb),
        ..Default::default()
    }
}
