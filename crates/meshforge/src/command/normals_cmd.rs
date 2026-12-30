//! The shading commands: `shade_smooth`, `shade_flat`, `shade_auto_smooth`,
//! `mark_sharp`, `clear_sharp`, `weighted_normals`, `recalculate_normals`,
//! `flip_normals` and `set_normals` (see [`crate::ops::shading`]).

use super::edit_ops::OpOutcome;
use super::types::*;
use super::{select, Saved, Session};
use crate::attr::{AttrDomain, NORMAL};
use crate::ops;
use crate::{EdgeId, FaceId, Mesh, VertId};

/// The object's shading afterwards, with `changed`.
pub(super) fn shading_info(m: &Mesh, changed: usize) -> ShadingInfo {
    let flat = m.faces().filter(|&f| ops::is_flat(m, f)).count();
    ShadingInfo {
        changed,
        flat_faces: flat,
        smooth_faces: m.num_faces() - flat,
        sharp_edges: m.num_sharp(),
        custom_normals: ops::has_shading(m)
            && (m.attr(AttrDomain::Corner, NORMAL).is_some()
                || m.attr(AttrDomain::Vertex, NORMAL).is_some()),
        ..Default::default()
    }
}

/// `query` `shading`.
pub(super) fn query_info(m: &Mesh, limit: usize) -> (ShadingInfo, bool) {
    let mut i = shading_info(m, 0);
    let edges = m.sharp_edges();
    i.winding_conflicts = Some(ops::winding_conflicts(m));
    i.edges = edges
        .iter()
        .take(limit)
        .map(|&e| {
            let (a, b) = m.edge_vertices(e);
            [a.raw(), b.raw()]
        })
        .collect();
    (i, edges.len() > limit)
}

fn angle(field: &str, a: f32) -> Result<f32, CommandError> {
    if a.is_finite() && (0.0..=180.0).contains(&a) {
        Ok(a)
    } else {
        Err(CommandError::invalid_with(
            field,
            format!("must be in 0..=180 degrees, got {a}"),
            "0..=180",
            "30 keeps boxes crisp and cylinders round",
        ))
    }
}

impl Session {
    /// Faces from `faces` (checked, non-empty), the face selection
    /// (`target: "selection"`), or `None` for the whole object.
    fn shading_faces(
        &self,
        idx: usize,
        faces: Option<Vec<u32>>,
        target: Option<Target>,
    ) -> Result<Option<Vec<FaceId>>, CommandError> {
        if faces.is_some() && target.is_some() {
            return Err(CommandError::invalid(
                "target",
                "give faces or target, not both",
            ));
        }
        if faces.is_none() && target != Some(Target::Selection) {
            return Ok(None);
        }
        Ok(Some(
            self.resolve_faces(idx, faces)?
                .into_iter()
                .map(FaceId::new)
                .collect(),
        ))
    }

    /// Before the first shading change that freezes the auto smooth look
    /// ([`ops::ensure_shading`]) of an object with modifiers: the look is
    /// frozen on the cage, so check that the evaluated (exported) mesh
    /// still looks exactly the same, and refuse the command if not.
    fn check_shading_start(&self, idx: usize, op: &str) -> Result<(), CommandError> {
        let o = &self.objects[idx];
        if o.modifiers.is_empty() || ops::has_shading(&o.mesh) {
            return Ok(());
        }
        let before = o.modifiers.evaluate(&o.mesh).mesh;
        let mut frozen = o.mesh.clone();
        // As the edit would: stored normals (an import's) do not survive
        // the first shading change.
        super::strip_normals(&mut frozen);
        ops::ensure_shading(&mut frozen);
        let after = o.modifiers.evaluate(&frozen).mesh;
        let same = before.he.len() == after.he.len()
            && ops::effective_normals(&before)
                .iter()
                .zip(ops::effective_normals(&after).iter())
                .all(|(a, b)| a.map(f32::to_bits) == b.map(f32::to_bits));
        if same {
            return Ok(());
        }
        Err(CommandError::invalid(
            "object",
            format!(
                "{op}: '{}' has no shading state yet (it shows auto smooth at 30 degrees on its evaluated mesh), and its modifiers would not keep that look once it is frozen on the cage, so this would change faces you did not name. First set every face: shade_auto_smooth (angle_deg 30 keeps the cage's look), shade_smooth or shade_flat on the whole object; or apply the modifiers",
                o.name
            ),
        ))
    }

    /// `shade_smooth` / `shade_flat`.
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn shade(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        faces: Option<Vec<u32>>,
        target: Option<Target>,
        flat: bool,
        keep_sharp_edges: bool,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&object)?;
        let fs = self.shading_faces(idx, faces, target)?;
        if let Some(fs) = &fs {
            // Only some faces: the others keep their look. Checked when a
            // named face's flag changes, or when their edges may be cleared
            // (on an object without shading state the freeze marks edges
            // first, so the flags read here do not tell); a no-op stays one,
            // also in a batch.
            let m = &self.objects[idx].mesh;
            let changes = !keep_sharp_edges
                || fs
                    .iter()
                    .filter(|&&f| m.is_face_alive(f))
                    .any(|&f| ops::is_flat(m, f) != flat);
            if changes {
                self.check_shading_start(idx, op)?;
            }
        }
        let res = self.run_edit(tx, op, idx, move |m| {
            let fresh = !ops::has_shading(m);
            let mut changed = ops::set_flat(m, fs.as_deref(), flat);
            if !keep_sharp_edges {
                match &fs {
                    None => {
                        changed += m.num_sharp();
                        m.clear_sharp();
                    }
                    // Only the edges of the given faces.
                    Some(fs) => {
                        let es: Vec<EdgeId> = fs
                            .iter()
                            .filter(|&&f| m.is_face_alive(f))
                            .flat_map(|&f| m.face_halfedges(f).map(|h| h.edge()))
                            .collect();
                        for e in es {
                            if m.set_sharp(e, false) {
                                changed += 1;
                            }
                        }
                    }
                }
            }
            let mut warnings = Vec::new();
            if fresh && fs.is_none() && !flat {
                // Every face goes from auto smooth to smooth.
                changed = m.num_faces();
            } else if fresh && changed == 0 {
                // The faces already looked this way: leave no state.
                ops::clear_shading(m);
            }
            if changed == 0 {
                warnings.push(format!(
                    "{op}: every face already looked {}; nothing changed",
                    if flat { "flat" } else { "smooth" }
                ));
            }
            Ok(OpOutcome {
                warnings,
                // Nothing changed: custom normals stay.
                keep_normals: changed == 0,
                shading: Some(shading_info(m, changed)),
                ..Default::default()
            })
        })?;
        Ok(res)
    }

    /// `shade_auto_smooth`.
    pub(super) fn shade_auto_smooth(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        angle_deg: Option<f32>,
        keep_sharp_edges: bool,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&object)?;
        let a = angle("angle_deg", angle_deg.unwrap_or(30.0))?;
        self.run_edit(tx, op, idx, move |m| {
            let changed = ops::shade_auto_smooth(m, a, keep_sharp_edges);
            Ok(OpOutcome {
                shading: Some(shading_info(m, changed)),
                ..Default::default()
            })
        })
    }

    /// `mark_sharp` / `clear_sharp`.
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn mark_sharp(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        edges: Option<Vec<[u32; 2]>>,
        sel: Option<EdgeSelect>,
        from_seams: bool,
        angle_deg: Option<f32>,
        clear: bool,
        all: bool,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&object)?;
        let o = &self.objects[idx];
        let m = &o.mesh;
        let given: Vec<&str> = [
            ("edges", edges.is_some()),
            ("select", sel.is_some()),
            ("from_seams", from_seams),
            ("angle_deg", angle_deg.is_some()),
            ("all", all),
        ]
        .iter()
        .filter(|x| x.1)
        .map(|x| x.0)
        .collect();
        if given.len() > 1 {
            return Err(CommandError::invalid(
                given[1],
                format!(
                    "give one of edges, select, from_seams, angle_deg{} (got {}); with none, the selection's edges are used",
                    if clear { " or all" } else { "" },
                    given.join(" and ")
                ),
            ));
        }
        let mut warnings = Vec::new();
        let mut target: Vec<EdgeId> = if let Some(pairs) = edges {
            let mut out = Vec::with_capacity(pairs.len());
            for pair in pairs {
                select::check_vertices(m, &o.name, &pair)?;
                let h = m
                    .find_halfedge(VertId::new(pair[0]), VertId::new(pair[1]))
                    .ok_or_else(|| CommandError::EdgeNotFound {
                        object: o.name.clone(),
                        edge: pair,
                    })?;
                out.push(h.edge());
            }
            out
        } else if let Some(s) = sel {
            select::evaluate_edges(m, &o.name, &o.selection, &s, "select")?
        } else if from_seams {
            m.seam_edges()
        } else if let Some(a) = angle_deg {
            ops::edges_sharper_than(m, angle("angle_deg", a)?)
        } else if all {
            m.sharp_edges()
        } else {
            super::uv_cmd::selection_edges(m, &o.selection)
        };
        target.sort_unstable_by_key(|e| e.raw());
        target.dedup();
        if target.is_empty() {
            warnings.push(format!(
                "{op}: no edges matched; nothing changed. Give edges, select (e.g. {{\"sharper_than_deg\":30}}), from_seams or angle_deg, or select faces/vertices first"
            ));
        }
        let stored = m.attr(AttrDomain::Corner, NORMAL).is_some()
            || m.attr(AttrDomain::Vertex, NORMAL).is_some();
        // Custom normals (set by the shading commands, or a meshforge glTF
        // with shading) export as they are; other stored normals (an
        // import's) are not exported by an object without shading state, so
        // they are dropped once the sharp edges take effect.
        let custom = stored && ops::has_shading(m);
        // Edges whose look changes; none is a no-op, which leaves no state.
        // An object without shading state shows auto smooth, so there
        // marking an edge auto smooth makes hard changes nothing (and, with
        // nothing marked, clearing changes nothing either).
        let fresh = !ops::has_shading(m);
        let changed = if fresh && !clear {
            let mut hard = vec![false; m.halfedge_slots() / 2];
            for e in ops::auto_hard_edges(m, ops::DEFAULT_AUTO_SMOOTH_DEG) {
                hard[e.index()] = true;
            }
            target.iter().filter(|&&e| hard[e.index()] == clear).count()
        } else {
            target.iter().filter(|&&e| m.is_sharp(e) == clear).count()
        };
        if changed > 0 {
            self.check_shading_start(idx, op)?;
        }
        self.run_edit(tx, op, idx, move |m| {
            if changed == 0 {
                if !target.is_empty() {
                    warnings.push(format!(
                        "{op}: every matched edge was already {}; nothing changed{}",
                        if clear { "smooth (not marked sharp)" } else { "sharp" },
                        if fresh {
                            " (an object without shading is auto smoothed at 30 degrees; shade_smooth smooths every edge)"
                        } else {
                            ""
                        }
                    ));
                }
            } else {
                // An object without shading state shows auto smooth: freeze
                // that look (its hard edges marked sharp) first, so only the
                // asked edges change.
                if fresh {
                    ops::ensure_shading(m);
                }
                for &e in &target {
                    m.set_sharp(e, !clear);
                }
                ops::add_shading_layer(m);
            }
            if changed > 0 && custom {
                warnings.push(format!(
                    "{op}: the object has custom normals, which export as they are and ignore sharp edges; set_normals with clear:true (or shade_smooth) to shade from the sharp edges"
                ));
            }
            Ok(OpOutcome {
                warnings,
                keep_normals: custom || changed == 0,
                shading: Some(shading_info(m, changed)),
                ..Default::default()
            })
        })
    }

    /// `weighted_normals`.
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn weighted_normals_cmd(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        mode: Option<WeightModeArg>,
        weight: Option<u32>,
        threshold: Option<f32>,
        keep_sharp: bool,
        faces: Option<Vec<u32>>,
        target: Option<Target>,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&object)?;
        let weight = weight.unwrap_or(50);
        if !(1..=100).contains(&weight) {
            return Err(CommandError::invalid_with(
                "weight",
                format!("must be in 1..=100, got {weight}"),
                "1..=100",
                "50 weighs by area/angle alone; higher favours the large faces",
            ));
        }
        let threshold = threshold.unwrap_or(0.01);
        if !threshold.is_finite() || threshold < 0.0 {
            return Err(CommandError::invalid(
                "threshold",
                format!("must be a finite number >= 0, got {threshold}"),
            ));
        }
        let fs = self.shading_faces(idx, faces, target)?;
        let opts = ops::WeightedNormalOptions {
            mode: match mode.unwrap_or(WeightModeArg::FaceArea) {
                WeightModeArg::FaceArea => ops::WeightMode::FaceArea,
                WeightModeArg::CornerAngle => ops::WeightMode::CornerAngle,
                WeightModeArg::FaceAreaAngle => ops::WeightMode::FaceAreaAngle,
            },
            weight,
            threshold,
            keep_sharp,
        };
        self.run_edit(tx, op, idx, move |m| {
            let n = ops::weighted_normals(m, &opts);
            let changed = ops::set_custom_normals(m, fs.as_deref(), |h| n[h.index()]);
            Ok(OpOutcome {
                keep_normals: true,
                shading: Some(shading_info(m, changed)),
                ..Default::default()
            })
        })
    }

    /// `recalculate_normals` / `flip_normals`.
    #[inline(never)]
    pub(super) fn orient(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        recalc: Option<bool>,
        faces: Option<Vec<u32>>,
        target: Option<Target>,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&object)?;
        let fs = self.shading_faces(idx, faces, target)?;
        let old_marks = self.as_070();
        self.run_edit(tx, op, idx, move |m| {
            let had_custom = m.attr(AttrDomain::Corner, NORMAL).is_some();
            let r = match recalc {
                Some(inside) => ops::recalculate_normals_as(m, inside, fs.as_deref(), old_marks),
                None => ops::flip_faces_as(m, fs.as_deref(), old_marks),
            };
            let mut warnings = Vec::new();
            if r.flipped == 0 {
                warnings.push(format!(
                    "{op}: every face already pointed the asked way; nothing changed"
                ));
            }
            if r.dropped > 0 {
                warnings.push(format!(
                    "{op}: dropped {} degenerate faces (fewer than 3 distinct corners once the rejoined borders were welded)",
                    r.dropped
                ));
            }
            let mut info = shading_info(m, r.flipped);
            info.flipped = Some(r.flipped);
            if recalc.is_some() {
                info.regions = Some(r.regions);
            }
            Ok(OpOutcome {
                warnings,
                remap: r.remap,
                // Stored custom normals were turned with their faces.
                keep_normals: had_custom && ops::has_shading(m),
                shading: Some(info),
                ..Default::default()
            })
        })
    }

    /// `set_normals`.
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn set_normals(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        direction: Option<[f32; 3]>,
        from_object: Option<String>,
        clear: bool,
        faces: Option<Vec<u32>>,
        target: Option<Target>,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&object)?;
        let given: Vec<&str> = [
            ("direction", direction.is_some()),
            ("from_object", from_object.is_some()),
            ("clear", clear),
        ]
        .iter()
        .filter(|x| x.1)
        .map(|x| x.0)
        .collect();
        if given.len() != 1 {
            return Err(CommandError::invalid(
                given.get(1).copied().unwrap_or("direction"),
                format!(
                    "give exactly one of direction, from_object or clear (got {})",
                    if given.is_empty() {
                        "none".to_string()
                    } else {
                        given.join(" and ")
                    }
                ),
            ));
        }
        let fs = self.shading_faces(idx, faces, target)?;
        if clear {
            if fs.is_some() {
                return Err(CommandError::invalid(
                    "clear",
                    "clears every custom normal of the object; leave out faces and target",
                ));
            }
            return self.run_edit(tx, op, idx, |m| {
                let had = m.attr(AttrDomain::Corner, NORMAL).is_some()
                    || m.attr(AttrDomain::Vertex, NORMAL).is_some();
                // Removed here (not only by the edit's strip afterwards) so
                // the reply's shading says so.
                m.remove_attr(AttrDomain::Corner, NORMAL);
                m.remove_attr(AttrDomain::Vertex, NORMAL);
                Ok(OpOutcome {
                    warnings: if had {
                        Vec::new()
                    } else {
                        vec![format!(
                            "{op}: the object has no custom normals; nothing changed"
                        )]
                    },
                    shading: Some(shading_info(m, 0)),
                    ..Default::default()
                })
            });
        }
        if let Some(d) = direction {
            let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            if !(len.is_finite() && len > 1e-12) {
                return Err(CommandError::invalid(
                    "direction",
                    "must be a finite, non-zero vector",
                ));
            }
            return self.run_edit(tx, op, idx, move |m| {
                let changed = ops::set_custom_normals(m, fs.as_deref(), |_| d);
                Ok(OpOutcome {
                    keep_normals: true,
                    shading: Some(shading_info(m, changed)),
                    ..Default::default()
                })
            });
        }
        let src_name = from_object.expect("checked above");
        let si = self.require(&src_name)?;
        if si == idx {
            return Err(CommandError::invalid(
                "from_object",
                "must be another object",
            ));
        }
        let src = self.objects[si].evaluated();
        if src.num_faces() == 0 {
            return Err(CommandError::invalid(
                "from_object",
                format!("'{src_name}' has no faces"),
            ));
        }
        self.run_edit(tx, op, idx, move |m| {
            let per_corner = ops::nearest_surface_normals(m, &src);
            let changed = ops::set_custom_normals(m, fs.as_deref(), |h| per_corner[h.index()]);
            Ok(OpOutcome {
                keep_normals: true,
                shading: Some(shading_info(m, changed)),
                ..Default::default()
            })
        })
    }
}
