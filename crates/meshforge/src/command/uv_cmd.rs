//! `mark_seam`, `uv_pin` and `uv_relax`: hand-made UV seams, pins and
//! relaxing (the UV editing ops besides `uv_unwrap`).

use super::edit_ops::OpOutcome;
use super::types::*;
use super::{select, Saved, Session};
use crate::attr::AttrDomain;
#[cfg(feature = "uv")]
use crate::attr::NORMAL;
use crate::{EdgeId, Mesh, VertId};

/// The UV layer an op names (`uv0` by default), checked.
#[cfg(feature = "uv")]
fn uv_layer(layer: Option<String>) -> Result<String, CommandError> {
    let l = layer.unwrap_or_else(|| crate::attr::UV0.to_string());
    if l.is_empty() || l == NORMAL || l.ends_with("_pin") {
        return Err(CommandError::invalid(
            "layer",
            "must be a UV layer name such as uv0 or uv1",
        ));
    }
    Ok(l)
}

impl Session {
    /// `mark_seam`.
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn mark_seam(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        edges: Option<Vec<[u32; 2]>>,
        sel: Option<EdgeSelect>,
        from_uv: Option<String>,
        clear: Option<bool>,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&object)?;
        let o = &self.objects[idx];
        let m = &o.mesh;
        let given: Vec<&str> = [
            ("edges", edges.is_some()),
            ("select", sel.is_some()),
            ("from_uv", from_uv.is_some()),
        ]
        .iter()
        .filter(|x| x.1)
        .map(|x| x.0)
        .collect();
        if given.len() > 1 {
            return Err(CommandError::invalid(
                given[1],
                format!(
                    "give one of edges, select or from_uv (got {}); with none, the selection's edges are used",
                    given.join(" and ")
                ),
            ));
        }
        let mut warnings = Vec::new();
        let target: Vec<EdgeId> = if let Some(pairs) = edges {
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
        } else if let Some(layer) = from_uv {
            match m.attr(AttrDomain::Corner, &layer).map(|a| a.kind()) {
                Some(crate::attr::AttrKind::Vec2) => {}
                Some(_) => {
                    return Err(CommandError::invalid(
                        "from_uv",
                        format!("'{layer}' is not a UV (Vec2 corner) layer"),
                    ))
                }
                None => {
                    return Err(CommandError::invalid(
                        "from_uv",
                        format!("'{}' has no UV layer '{layer}'", o.name),
                    ))
                }
            }
            seams_from_uv(m, &layer)
        } else {
            selection_edges(m, &o.selection)
        };
        if target.is_empty() {
            warnings.push(
                "mark_seam: no edges matched; nothing changed. Give edges, select (e.g. {\"edges\":\"border\",\"of\":{\"tag\":\"top\"}}) or select faces/vertices first"
                    .to_string(),
            );
        }
        let mark = !clear.unwrap_or(false);
        self.run_edit(tx, op, idx, move |m| {
            let changed = target.iter().filter(|&&e| m.set_seam(e, mark)).count();
            if changed == 0 && !target.is_empty() {
                warnings.push(format!(
                    "mark_seam: every matched edge was already {}; nothing changed",
                    if mark { "a seam" } else { "clear" }
                ));
            }
            Ok(OpOutcome {
                warnings,
                keep_normals: true,
                seams: Some(MarkInfo {
                    changed,
                    total: m.num_seams(),
                }),
                ..Default::default()
            })
        })
    }

    /// `uv_pin`.
    #[cfg(feature = "uv")]
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn uv_pin(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        layer: Option<String>,
        vertices: Option<Vec<u32>>,
        all: Option<bool>,
        clear: Option<bool>,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&object)?;
        let layer = uv_layer(layer)?;
        let o = &self.objects[idx];
        let m = &o.mesh;
        let all = all.unwrap_or(false);
        if all && vertices.is_some() {
            return Err(CommandError::invalid(
                "all",
                "give vertices or all, not both",
            ));
        }
        let pin = !clear.unwrap_or(false);
        if pin
            && m.attr(AttrDomain::Corner, &layer)
                .and_then(|a| a.as_vec2())
                .is_none()
        {
            return Err(CommandError::invalid(
                "layer",
                format!(
                    "'{}' has no UV layer '{layer}' to pin; run uv_unwrap first",
                    o.name
                ),
            ));
        }
        let mut warnings = Vec::new();
        let corners: Vec<crate::HalfEdgeId> = if all {
            m.faces().flat_map(|f| m.face_halfedges(f)).collect()
        } else if let Some(vs) = vertices {
            select::check_vertices(m, &o.name, &vs)?;
            corners_of_vertices(m, vs.iter().map(|&v| VertId::new(v)))
        } else {
            match o.selection.domain {
                Domain::Faces => o
                    .selection
                    .ids
                    .iter()
                    .flat_map(|&f| m.face_halfedges(crate::FaceId::new(f)))
                    .collect(),
                Domain::Vertices => {
                    corners_of_vertices(m, o.selection.ids.iter().map(|&v| VertId::new(v)))
                }
            }
        };
        if corners.is_empty() {
            warnings.push(
                "uv_pin: no corners matched; nothing changed. Give vertices or all, or select faces/vertices first"
                    .to_string(),
            );
        }
        self.run_edit(tx, op, idx, move |m| {
            let changed = crate::uv::set_pins(m, &layer, &corners, pin);
            Ok(OpOutcome {
                warnings,
                keep_normals: true,
                pins: Some(MarkInfo {
                    changed,
                    total: crate::uv::num_pinned(m, &layer),
                }),
                ..Default::default()
            })
        })
    }

    /// `uv_relax`.
    #[cfg(feature = "uv")]
    #[inline(never)]
    pub(super) fn uv_relax(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        layer: Option<String>,
        iterations: Option<u32>,
        selected_only: Option<bool>,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&object)?;
        let layer = uv_layer(layer)?;
        let o = &self.objects[idx];
        let m = &o.mesh;
        match m.attr(AttrDomain::Corner, &layer).map(|a| a.kind()) {
            Some(crate::attr::AttrKind::Vec2) => {}
            _ => {
                return Err(CommandError::invalid(
                    "layer",
                    format!(
                        "'{}' has no UV layer '{layer}' to relax; run uv_unwrap first",
                        o.name
                    ),
                ))
            }
        }
        let iterations = iterations.unwrap_or(20);
        if !(1..=1000).contains(&iterations) {
            return Err(CommandError::invalid("iterations", "must be in 1 ..= 1000"));
        }
        let faces = if selected_only.unwrap_or(false) {
            let fs: Vec<crate::FaceId> = match o.selection.domain {
                Domain::Faces => o
                    .selection
                    .ids
                    .iter()
                    .map(|&f| crate::FaceId::new(f))
                    .collect(),
                // Faces with every vertex selected.
                Domain::Vertices => m
                    .faces()
                    .filter(|&f| {
                        m.face_vertices(f)
                            .all(|v| o.selection.ids.binary_search(&v.raw()).is_ok())
                    })
                    .collect(),
            };
            if fs.is_empty() {
                return Err(CommandError::invalid(
                    "selected_only",
                    "nothing is selected; select faces first or drop selected_only",
                ));
            }
            Some(fs)
        } else {
            None
        };
        let opts = crate::uv::RelaxOptions {
            layer: layer.clone(),
            iterations,
            faces,
        };
        self.run_edit(tx, op, idx, move |m| {
            let before = crate::uv::measure(m, &layer).unwrap_or_default();
            let r = crate::uv::relax(m, &opts).map_err(|e| super::edit_ops::failed("uv_relax", e))?;
            let after = crate::uv::measure(m, &layer).unwrap_or_default();
            let mut warnings = Vec::new();
            if r.skipped > 0 {
                warnings.push(format!(
                    "uv_relax: {} islands could not be relaxed (no UV or 3D area, or a fold) and were left as they are",
                    r.skipped
                ));
            }
            Ok(OpOutcome {
                warnings,
                keep_normals: true,
                uv: Some(UvInfo {
                    layer: layer.clone(),
                    charts: after.charts,
                    seam_edges: crate::uv::seams_from_layer(m, &layer).len(),
                    flipped: after.flipped,
                    pack_efficiency: after.pack_efficiency,
                    l2_stretch: after.l2_stretch,
                    max_stretch: after.max_stretch,
                    angle_distortion_deg: after.angle_distortion_deg,
                    relaxed_islands: Some(r.islands),
                    l2_stretch_before: Some(before.l2_stretch),
                    ..Default::default()
                }),
                ..Default::default()
            })
        })
    }
}

impl Session {
    /// `uv_lightmap`.
    #[cfg(feature = "uv")]
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn uv_lightmap(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        layer: Option<String>,
        resolution: Option<u32>,
        padding: Option<f32>,
        islands: Option<LightmapIslandsArg>,
        quality: Option<UvQualityLevel>,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&object)?;
        let layer = uv_layer(Some(layer.unwrap_or_else(|| "uv1".into())))?;
        if layer == crate::attr::UV0 {
            return Err(CommandError::invalid(
                "layer",
                "uv_lightmap writes a second UV layer and leaves uv0 (the texture UVs) alone: use uv1 (the default) or another uvN; for uv0 use uv_unwrap",
            ));
        }
        let mut opts = crate::uv::LightmapOptions {
            layer: layer.clone(),
            ..Default::default()
        };
        if let Some(r) = resolution {
            if !(16..=16384).contains(&r) {
                return Err(CommandError::invalid(
                    "resolution",
                    "must be in 16 ..= 16384",
                ));
            }
            opts.resolution = r;
        }
        if let Some(p) = padding {
            if !(p.is_finite() && (0.0..=64.0).contains(&p)) {
                return Err(CommandError::invalid(
                    "padding",
                    "must be in 0 ..= 64 texels",
                ));
            }
            opts.padding_px = p;
        }
        if opts.padding_px / opts.resolution as f32 > 0.2 {
            return Err(CommandError::invalid(
                "padding",
                "is more than 20% of the map at this resolution; raise resolution",
            ));
        }
        if let Some(i) = islands {
            opts.islands = match i {
                LightmapIslandsArg::Auto => crate::uv::LightmapIslands::Auto,
                LightmapIslandsArg::Faces => crate::uv::LightmapIslands::Faces,
                LightmapIslandsArg::Seams => crate::uv::LightmapIslands::Seams,
            };
        }
        if let Some(q) = quality {
            opts.quality = match q {
                UvQualityLevel::Standard => crate::uv::UvQuality::Standard,
                UvQualityLevel::High => crate::uv::UvQuality::High,
            };
        }
        if let Some(a) = self.objects[idx].mesh.attr(AttrDomain::Corner, &layer) {
            if a.kind() != crate::attr::AttrKind::Vec2 {
                return Err(CommandError::invalid(
                    "layer",
                    "exists and is not a Vec2 layer",
                ));
            }
        }
        self.run_edit(tx, op, idx, move |m| {
            let r = crate::uv::lightmap_pack(m, &opts)
                .map_err(|e| super::edit_ops::failed("uv_lightmap", e))?;
            let q = crate::uv::measure(m, &opts.layer).unwrap_or_default();
            // The packer's own margin note is replaced by the padding note
            // below (one warning, in texels).
            let mut warnings: Vec<String> = r
                .unwrap
                .warnings
                .iter()
                .filter(|w| !w.starts_with("margin "))
                .cloned()
                .collect();
            if r.padding_px + 1e-6 < opts.padding_px as f64 {
                warnings.push(format!(
                    "uv_lightmap: kept a padding of {:.2} texels, not {} ({} charts at resolution {}); raise resolution or use islands auto",
                    r.padding_px, opts.padding_px, r.unwrap.charts, opts.resolution
                ));
            }
            Ok(OpOutcome {
                warnings,
                keep_normals: true,
                uv: Some(UvInfo {
                    layer: opts.layer.clone(),
                    charts: r.unwrap.charts,
                    seam_edges: r.unwrap.seam_edges,
                    flipped: q.flipped,
                    pack_efficiency: q.pack_efficiency,
                    l2_stretch: q.l2_stretch,
                    max_stretch: q.max_stretch,
                    angle_distortion_deg: q.angle_distortion_deg,
                    padding_px: Some(r.padding_px),
                    ..Default::default()
                }),
                ..Default::default()
            })
        })
    }
}

impl Session {
    /// `uv_stitch`.
    #[cfg(feature = "uv")]
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn uv_stitch(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        layer: Option<String>,
        edges: Option<Vec<[u32; 2]>>,
        sel: Option<EdgeSelect>,
        snap_islands: Option<bool>,
        clear_seams: Option<bool>,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&object)?;
        let layer = uv_layer(layer)?;
        let o = &self.objects[idx];
        let m = &o.mesh;
        if m.attr(AttrDomain::Corner, &layer)
            .and_then(|a| a.as_vec2())
            .is_none()
        {
            return Err(CommandError::invalid(
                "layer",
                format!(
                    "'{}' has no UV layer '{layer}' to stitch; run uv_unwrap first",
                    o.name
                ),
            ));
        }
        if edges.is_some() && sel.is_some() {
            return Err(CommandError::invalid(
                "select",
                "give edges or select, not both",
            ));
        }
        let target: Vec<EdgeId> = if let Some(pairs) = edges {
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
        } else {
            selection_edges(m, &o.selection)
        };
        let opts = crate::uv::StitchOptions {
            layer: layer.clone(),
            snap_islands: snap_islands.unwrap_or(true),
            clear_seams: clear_seams.unwrap_or(true),
        };
        self.run_edit(tx, op, idx, move |m| {
            let seams_before = m.num_seams();
            let r = crate::uv::stitch(m, &target, &opts)
                .map_err(|e| super::edit_ops::failed("uv_stitch", e))?;
            let mut warnings = Vec::new();
            if r.stitched_edges == 0 {
                warnings.push(
                    "uv_stitch: no edge was stitched (none matched, or they are boundaries, already continuous or join mirrored islands)"
                        .to_string(),
                );
            } else if r.skipped_edges > 0 {
                warnings.push(format!(
                    "uv_stitch: {} edges skipped (boundaries, already continuous, or joining mirrored islands)",
                    r.skipped_edges
                ));
            }
            if r.pin_conflicts > 0 {
                warnings.push(format!(
                    "uv_stitch: {} stitched points left open: pinned corners with different UVs meet there (pins never move; unpin one side to close them)",
                    r.pin_conflicts
                ));
            }
            Ok(OpOutcome {
                warnings,
                keep_normals: true,
                // Clearing the stitched edges' seams is the point: report
                // it (this also keeps the dropped-seams warning quiet).
                seams: Some(MarkInfo {
                    changed: seams_before - m.num_seams(),
                    total: m.num_seams(),
                }),
                uv: Some(uv_info(m, &layer, |i| {
                    i.stitched_edges = Some(r.stitched_edges);
                    i.moved_islands = Some(r.moved_islands);
                })),
                ..Default::default()
            })
        })
    }

    /// `uv_align`.
    #[cfg(feature = "uv")]
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn uv_align(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        layer: Option<String>,
        mode: Option<UvAlignMode>,
        axis: Option<UvAlignAxis>,
        selected_only: Option<bool>,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&object)?;
        let layer = uv_layer(layer)?;
        let o = &self.objects[idx];
        let m = &o.mesh;
        if m.attr(AttrDomain::Corner, &layer)
            .and_then(|a| a.as_vec2())
            .is_none()
        {
            return Err(CommandError::invalid(
                "layer",
                format!(
                    "'{}' has no UV layer '{layer}' to align; run uv_unwrap first",
                    o.name
                ),
            ));
        }
        let mode = match mode.unwrap_or(UvAlignMode::Rotate) {
            UvAlignMode::Rotate => crate::uv::AlignMode::Rotate,
            UvAlignMode::Straighten => crate::uv::AlignMode::Straighten,
        };
        let axis = match axis.unwrap_or(UvAlignAxis::Auto) {
            UvAlignAxis::Auto => crate::uv::AlignAxis::Auto,
            UvAlignAxis::U => crate::uv::AlignAxis::U,
            UvAlignAxis::V => crate::uv::AlignAxis::V,
        };
        let selected: Vec<crate::FaceId> = match o.selection.domain {
            Domain::Faces => o
                .selection
                .ids
                .iter()
                .map(|&f| crate::FaceId::new(f))
                .collect(),
            Domain::Vertices => m
                .faces()
                .filter(|&f| {
                    m.face_vertices(f)
                        .all(|v| o.selection.ids.binary_search(&v.raw()).is_ok())
                })
                .collect(),
        };
        let only = selected_only.unwrap_or(mode == crate::uv::AlignMode::Straighten);
        if only && selected.is_empty() {
            return Err(CommandError::invalid(
                "selected_only",
                "nothing is selected; select faces first (straighten acts on the selection) or pass selected_only false",
            ));
        }
        let faces = only.then_some(selected);
        self.run_edit(tx, op, idx, move |m| {
            let r = crate::uv::align(m, &layer, mode, axis, faces.as_deref())
                .map_err(|e| super::edit_ops::failed("uv_align", e))?;
            let mut warnings = Vec::new();
            if r.pinned_islands > 0 {
                warnings.push(format!(
                    "uv_align: {} islands with pinned UVs left unrotated (unpin them to rotate)",
                    r.pinned_islands
                ));
            }
            if r.pinned_points > 0 {
                warnings.push(format!(
                    "uv_align: {} pinned UV points kept in place; the line goes through them",
                    r.pinned_points
                ));
            }
            Ok(OpOutcome {
                warnings,
                keep_normals: true,
                uv: Some(uv_info(m, &layer, |i| {
                    i.moved_islands = Some(r.islands);
                    i.moved_corners = Some(r.corners);
                })),
                ..Default::default()
            })
        })
    }
}

impl Session {
    /// `uv_texel`.
    #[cfg(feature = "uv")]
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn uv_texel(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: Option<String>,
        objects: Option<Vec<String>>,
        layer: Option<String>,
        mode: Option<UvTexelMode>,
        density: Option<f64>,
        resolution: Option<u32>,
    ) -> Result<CommandResult, CommandError> {
        let names: Vec<String> = match (object, objects) {
            (Some(o), None) => vec![o],
            (None, Some(os)) if !os.is_empty() => os,
            (Some(_), Some(_)) => {
                return Err(CommandError::invalid(
                    "objects",
                    "give object or objects, not both",
                ))
            }
            _ => return Err(CommandError::invalid("object", "give object (or objects)")),
        };
        let idxs: Vec<usize> = names
            .iter()
            .map(|n| self.require(n))
            .collect::<Result<_, _>>()?;
        let layer = uv_layer(layer)?;
        let res = resolution.unwrap_or(1024);
        if !(16..=16384).contains(&res) {
            return Err(CommandError::invalid(
                "resolution",
                "must be in 16 ..= 16384",
            ));
        }
        for &i in &idxs {
            let o = &self.objects[i];
            if o.mesh
                .attr(AttrDomain::Corner, &layer)
                .and_then(|a| a.as_vec2())
                .is_none()
            {
                return Err(CommandError::invalid(
                    "layer",
                    format!(
                        "'{}' has no UV layer '{layer}'; run uv_unwrap first",
                        o.name
                    ),
                ));
            }
        }
        let mode = mode.unwrap_or(UvTexelMode::Measure);
        let r = res as f64;
        let target = match (mode, density) {
            (UvTexelMode::Set, Some(d)) if d.is_finite() && d > 0.0 => Some(d / r),
            (UvTexelMode::Set, _) => {
                return Err(CommandError::invalid(
                    "density",
                    "set needs density: texels per metre at resolution, > 0",
                ))
            }
            (_, Some(_)) => return Err(CommandError::invalid("density", "only with mode set")),
            _ => None,
        };
        let stats_now = |s: &Session| {
            let ms: Vec<&Mesh> = idxs.iter().map(|&i| &s.objects[i].mesh).collect();
            crate::uv::texel_density_all(&ms, &layer)
                .map_err(|e| CommandError::invalid("layer", e.to_string()))
        };
        let before = stats_now(self)?;
        let info = |st: &crate::uv::TexelStats, cv_before: Option<f64>| TexelInfo {
            layer: layer.clone(),
            resolution: res,
            islands: st.islands.len(),
            mean: st.mean * r,
            min: st.min * r,
            max: st.max * r,
            cv: st.cv,
            cv_before,
        };
        if mode == UvTexelMode::Measure {
            let mut res = self.base_result(op, idxs[0]);
            res.texel = Some(info(&before, None));
            return Ok(res);
        }
        // One density for every object: the mean over all of them.
        let t = target.unwrap_or(before.mean);
        if crate::uv::not_positive(t) {
            return Err(CommandError::invalid(
                "object",
                "the islands have no UV or surface area",
            ));
        }
        let mut last = None;
        let mut pinned = 0;
        for &i in &idxs {
            let l = layer.clone();
            let mut held = 0;
            last = Some(self.run_edit(tx, op, i, |m| {
                held = crate::uv::set_texel_density(&mut [m], &l, Some(t))
                    .map_err(|e| super::edit_ops::failed("uv_texel", e))?
                    .pinned_islands;
                Ok(OpOutcome {
                    keep_normals: true,
                    ..Default::default()
                })
            })?);
            pinned += held;
        }
        let mut res = last.expect("at least one object");
        let after = stats_now(self)?;
        if pinned > 0 {
            res.warnings.push(format!(
                "uv_texel: {pinned} islands with pinned UVs left at their density (unpin them to scale)"
            ));
        }
        res.texel = Some(info(&after, Some(before.cv)));
        res.changed_objects = idxs.iter().map(|&i| self.objects[i].name.clone()).collect();
        res.warnings.push(
            "uv_texel scaled islands about their centres without repacking: run uv_unwrap (or uv_lightmap) if they must not overlap or must fit the unit square"
                .into(),
        );
        Ok(res)
    }
}

impl Session {
    /// `uv_udim`.
    #[cfg(feature = "uv")]
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn uv_udim(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        layer: Option<String>,
        tiles: Option<u32>,
        assign: Option<UvUdimAssign>,
        margin: Option<f32>,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&object)?;
        let layer = uv_layer(layer)?;
        let o = &self.objects[idx];
        if o.mesh
            .attr(AttrDomain::Corner, &layer)
            .and_then(|a| a.as_vec2())
            .is_none()
        {
            return Err(CommandError::invalid(
                "layer",
                format!(
                    "'{}' has no UV layer '{layer}'; run uv_unwrap first",
                    o.name
                ),
            ));
        }
        let mut opts = crate::uv::UdimOptions {
            layer: layer.clone(),
            ..Default::default()
        };
        if let Some(t) = tiles {
            if !(1..=100).contains(&t) {
                return Err(CommandError::invalid("tiles", "must be in 1 ..= 100"));
            }
            opts.tiles = t;
        }
        if let Some(m) = margin {
            if !(m.is_finite() && (0.0..=0.2).contains(&m)) {
                return Err(CommandError::invalid("margin", "must be in 0 ..= 0.2"));
            }
            opts.margin = m;
        }
        if let Some(a) = assign {
            opts.assign = match a {
                UvUdimAssign::Balance => crate::uv::UdimAssign::Balance,
                UvUdimAssign::Keep => crate::uv::UdimAssign::Keep,
            };
        }
        self.run_edit(tx, op, idx, move |m| {
            let r = crate::uv::pack_udim(m, &opts)
                .map_err(|e| super::edit_ops::failed("uv_udim", e))?;
            Ok(OpOutcome {
                warnings: r.warnings.clone(),
                keep_normals: true,
                udim: Some(
                    r.tiles
                        .iter()
                        .map(|&(tile, islands, efficiency)| UdimTileInfo {
                            tile,
                            islands,
                            efficiency,
                        })
                        .collect(),
                ),
                uv: Some(uv_info(m, &layer, |_| {})),
                ..Default::default()
            })
        })
    }
}

/// The `uv` reply of a UV edit: the layer's metrics, then `extra`.
#[cfg(feature = "uv")]
fn uv_info(m: &Mesh, layer: &str, extra: impl FnOnce(&mut UvInfo)) -> UvInfo {
    let q = crate::uv::measure(m, layer).unwrap_or_default();
    let mut i = UvInfo {
        layer: layer.to_string(),
        charts: q.charts,
        seam_edges: crate::uv::seams_from_layer(m, layer).len(),
        flipped: q.flipped,
        pack_efficiency: q.pack_efficiency,
        l2_stretch: q.l2_stretch,
        max_stretch: q.max_stretch,
        angle_distortion_deg: q.angle_distortion_deg,
        ..Default::default()
    };
    extra(&mut i);
    i
}

/// Edges of the selection: the border of a face selection, or the edges
/// with both ends in a vertex selection.
pub(super) fn selection_edges(m: &Mesh, sel: &super::select::Selection) -> Vec<EdgeId> {
    match sel.domain {
        Domain::Faces => {
            let mut inside = vec![false; m.face_slots()];
            for &f in &sel.ids {
                inside[f as usize] = true;
            }
            let is_in = |h: crate::HalfEdgeId| m.face(h).is_some_and(|f| inside[f.index()]);
            m.edges()
                .filter(|&e| is_in(e.halfedge(0)) != is_in(e.halfedge(1)))
                .collect()
        }
        Domain::Vertices => m
            .edges()
            .filter(|&e| {
                let (a, b) = m.edge_vertices(e);
                sel.ids.binary_search(&a.raw()).is_ok() && sel.ids.binary_search(&b.raw()).is_ok()
            })
            .collect(),
    }
}

/// Edges where the UV layer `layer` is discontinuous.
#[cfg(feature = "uv")]
fn seams_from_uv(m: &Mesh, layer: &str) -> Vec<EdgeId> {
    crate::uv::seams_from_layer(m, layer)
}

#[cfg(not(feature = "uv"))]
fn seams_from_uv(m: &Mesh, layer: &str) -> Vec<EdgeId> {
    let Some(uv) = m.attr(AttrDomain::Corner, layer).and_then(|a| a.as_vec2()) else {
        return Vec::new();
    };
    let same = |a: usize, b: usize| uv[a].map(f32::to_bits) == uv[b].map(f32::to_bits);
    m.edges()
        .filter(|&e| {
            let h = e.halfedge(0);
            let t = h.twin();
            !m.is_boundary_edge(e)
                && !(same(h.index(), m.next(t).index()) && same(m.next(h).index(), t.index()))
        })
        .collect()
}

/// Face corners at the given vertices.
#[cfg(feature = "uv")]
fn corners_of_vertices(m: &Mesh, vs: impl Iterator<Item = VertId>) -> Vec<crate::HalfEdgeId> {
    let mut out = Vec::new();
    for v in vs {
        out.extend(m.vertex_outgoing(v).filter(|&h| m.face(h).is_some()));
    }
    out
}
