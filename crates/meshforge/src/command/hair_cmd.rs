//! Hair objects: `hair_generate` and `hair_interpolate`
//! (`meshforge::strands`), their summary, glTF line export and the guard
//! that keeps mesh-only commands off them.
//!
//! A hair object is a [`SessionObject`] with an empty mesh and a
//! [`HairObject`]: strands rooted on a named surface mesh. It takes part in
//! undo, checkpoints, `delete_object`, `rename_object`, `query` and
//! `export_glb` like any object; mesh edit commands refuse it.

use super::types::*;
use super::{Saved, Session, SessionObject};
use crate::attr::{AttrData, AttrDomain};
use crate::strands::{
    self, Curves, DistributeOptions, GenerateOptions, InterpolateOptions, StrandsError, Surface,
};
use serde_json::json;
use std::sync::Arc;

/// Default strand count of `hair_generate` without `count` or `density`.
const DEF_COUNT: u32 = 1000;
/// Default children per guide of `hair_interpolate`.
const DEF_CHILDREN_PER_GUIDE: u64 = 10;
/// Default points per strand.
const DEF_POINTS: u32 = 8;

/// What a hair object holds.
#[derive(Clone, Debug, PartialEq)]
pub struct HairObject {
    /// The strands.
    pub curves: Curves,
    /// Guides or children.
    pub kind: HairKind,
    /// Name of the mesh the roots are attached to (as it was named when
    /// the hair was made).
    pub surface: Option<String>,
    /// Children: the guide hair object they came from.
    pub guides: Option<String>,
}

/// Guide strands or interpolated children.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HairKind {
    /// From `hair_generate`.
    Guides,
    /// From `hair_interpolate`.
    Children,
}

impl HairObject {
    /// Summary for results.
    pub fn info(&self) -> HairInfo {
        let ls = strands::metrics::length_stats(&self.curves);
        HairInfo {
            kind: match self.kind {
                HairKind::Guides => "guides".into(),
                HairKind::Children => "children".into(),
            },
            strands: self.curves.len(),
            points: self.curves.num_points(),
            points_per_strand: self.curves.uniform_points(),
            surface: self.surface.clone(),
            guides: self.guides.clone(),
            length: [ls.min as f32, ls.mean as f32, ls.max as f32],
            radius: self.curves.width.first().copied().unwrap_or(strands::DEFAULT_WIDTH),
            colored: !(self.curves.melanin.is_empty() && self.curves.color.is_empty()),
        }
    }

    /// Approximate heap bytes.
    pub(crate) fn approx_bytes(&self) -> usize {
        self.curves.approx_bytes() + 128
    }

    /// The strands as a glTF line set named `name`.
    pub(crate) fn line_set(&self, name: &str) -> crate::io::gltf::LineSet {
        let c = &self.curves;
        let np = c.num_points();
        let mut radius = Vec::with_capacity(np);
        for i in 0..c.len() {
            radius.extend(c.radius_at(i));
        }
        // Per-strand values repeated on each of the strand's points.
        let per_point = |f: &dyn Fn(usize) -> f32| -> Vec<f32> {
            let mut v = Vec::with_capacity(np);
            for (i, w) in c.offsets.windows(2).enumerate() {
                v.extend(std::iter::repeat_n(f(i), (w[1] - w[0]) as usize));
            }
            v
        };
        let mut point_attrs = Vec::new();
        if !c.melanin.is_empty() {
            point_attrs.push(("_MELANIN".to_string(), per_point(&|i| c.melanin_of(i))));
        }
        if !c.melanin_redness.is_empty() {
            point_attrs.push(("_MELANIN_REDNESS".to_string(), per_point(&|i| c.melanin_redness_of(i))));
        }
        let mut colors = Vec::new();
        if !(c.melanin.is_empty() && c.color.is_empty()) {
            colors.reserve(np);
            for (i, w) in c.offsets.windows(2).enumerate() {
                colors.extend(std::iter::repeat_n(c.color_of(i), (w[1] - w[0]) as usize));
            }
        }
        let mut extras = serde_json::Map::new();
        extras.insert(
            "kind".into(),
            json!(match self.kind {
                HairKind::Guides => "hair_guides",
                HairKind::Children => "hair_children",
            }),
        );
        if let Some(s) = &self.surface {
            extras.insert("surface".into(), json!(s));
        }
        if let Some(p) = c.uniform_points() {
            extras.insert("points_per_curve".into(), json!(p));
        }
        crate::io::gltf::LineSet {
            name: name.to_string(),
            positions: c.positions.clone(),
            offsets: c.offsets.clone(),
            radius,
            point_attrs,
            colors,
            material: None,
            extras,
        }
    }
}

fn strands_err(op: &str, e: StrandsError) -> CommandError {
    match e {
        StrandsError::EmptySurface => CommandError::invalid_with(
            "faces",
            "the surface has no faces with area where hair may grow (check faces, tag, selected and vertex_group)",
            "a mask that keeps some faces with area",
            "drop the mask to grow on the whole surface",
        ),
        StrandsError::Invalid(m) => CommandError::OpFailed {
            op: op.into(),
            reason: m,
        },
    }
}

/// Mask arguments shared by the hair ops.
pub(super) struct MaskArgs<'a> {
    pub faces: &'a Option<Vec<u32>>,
    pub tag: &'a Option<String>,
    pub selected: Option<bool>,
    pub vertex_group: &'a Option<String>,
    pub min_distance: Option<f32>,
    /// A texture map (density for generate / interpolate, strength for the
    /// grooming ops and brushes) and the field it came from.
    pub texture: &'a Option<TextureMaskArg>,
    pub texture_field: &'static str,
}

impl Session {
    /// Index of mesh object `name` that hair may grow on.
    fn hair_surface(&self, field: &str, name: &str) -> Result<usize, CommandError> {
        let i = self.require(name)?;
        let o = &self.objects[i];
        if o.hair.is_some() {
            return Err(CommandError::invalid_with(
                field,
                format!("{name} is a hair object; hair grows on a mesh"),
                "a mesh object",
                "name the mesh the hair should grow on",
            ));
        }
        if o.mesh.num_faces() == 0 {
            return Err(CommandError::invalid(field, format!("{name} has no faces")));
        }
        Ok(i)
    }

    /// Root distribution options from the count / density / mask args.
    pub(super) fn hair_distribute(
        &self,
        surf: usize,
        count: Option<u32>,
        density: Option<f32>,
        default_count: u64,
        seed: Option<u32>,
        mask: &MaskArgs,
    ) -> Result<DistributeOptions, CommandError> {
        let o = &self.objects[surf];
        let m = &o.mesh;
        if count.is_some() && density.is_some() {
            return Err(CommandError::invalid("density", "give count or density, not both"));
        }
        if let Some(d) = density {
            if !(d.is_finite() && d > 0.0) {
                return Err(CommandError::invalid_with(
                    "density",
                    format!("must be > 0, got {d}"),
                    "> 0",
                    "strands per square unit of surface, e.g. 20000 for fur on a 1 m^2 body",
                ));
            }
        }
        let count = match (count, density) {
            (Some(c), _) => Some(c),
            (None, Some(_)) => None,
            (None, None) => Some(default_count.min(u32::MAX as u64) as u32),
        };
        let mut face_mask: Option<Vec<bool>> = None;
        let mut and_mask = |ids: &mut dyn Iterator<Item = u32>| {
            let mut mk = vec![false; m.face_slots()];
            for f in ids {
                if let Some(x) = mk.get_mut(f as usize) {
                    *x = true;
                }
            }
            face_mask = Some(match face_mask.take() {
                None => mk,
                Some(old) => old.iter().zip(&mk).map(|(a, b)| *a && *b).collect(),
            });
        };
        if let Some(f) = mask.faces {
            if f.is_empty() {
                return Err(CommandError::invalid("faces", "must not be empty; omit it to use every face"));
            }
            super::select::check_faces(m, &o.name, f)?;
            and_mask(&mut f.iter().copied());
        }
        if let Some(t) = mask.tag {
            let Some(mk) = super::tags::mask(m, t) else {
                return Err(super::tags::unknown(m, &o.name, "tag", t));
            };
            and_mask(&mut mk.iter().enumerate().filter(|x| *x.1).map(|x| x.0 as u32));
        }
        if mask.selected == Some(true) {
            if o.selection.domain != Domain::Faces || o.selection.is_empty() {
                return Err(CommandError::EmptySelection {
                    object: o.name.clone(),
                    needed: Domain::Faces,
                    current: o.selection.domain,
                });
            }
            and_mask(&mut o.selection.ids.iter().copied());
        }
        let vertex_weight = match mask.vertex_group {
            None => None,
            Some(g) => Some(self.vertex_group(surf, g)?),
        };
        let min_distance = mask.min_distance.unwrap_or(0.0);
        if !(min_distance.is_finite() && min_distance >= 0.0 && super::in_coord_range(min_distance)) {
            return Err(CommandError::invalid_with(
                "min_distance",
                format!("must be >= 0, got {min_distance}"),
                "0..=1e9",
                "0 turns spacing off",
            ));
        }
        let density_texture = match mask.texture {
            None => None,
            Some(t) => Some(self.root_texture(surf, mask.texture_field, t)?),
        };
        Ok(DistributeOptions {
            count,
            density: density.unwrap_or(0.0),
            seed: seed.unwrap_or(0),
            face_mask,
            vertex_weight,
            min_distance,
            density_texture,
        })
    }

    /// Per-vertex weights of `group` on object `idx`: a vertex float
    /// layer, or a bone's skin weights.
    fn vertex_group(&self, idx: usize, group: &str) -> Result<Vec<f32>, CommandError> {
        let o = &self.objects[idx];
        let m = &o.mesh;
        if let Some(AttrData::F32(v)) = m.attr(AttrDomain::Vertex, group) {
            return Ok(v.clone());
        }
        if let (Some(sk), Some(w)) = (o.skeleton.as_deref().and_then(|s| self.skeleton(s)), m.skin_weights()) {
            if let Some(b) = sk.find(group) {
                return Ok((0..m.vertex_slots())
                    .map(|v| {
                        if v < w.len() {
                            w.get(v).iter().filter(|i| i.bone == b).map(|i| i.weight).sum()
                        } else {
                            0.0
                        }
                    })
                    .collect());
            }
        }
        let floats: Vec<&str> = m
            .attr_names(AttrDomain::Vertex)
            .filter(|n| matches!(m.attr(AttrDomain::Vertex, n), Some(AttrData::F32(_))))
            .collect();
        Err(CommandError::invalid_with(
            "vertex_group",
            format!("{} has no vertex float layer or skeleton bone named {group}", o.name),
            if floats.is_empty() {
                "a bone of the object's skeleton".to_string()
            } else {
                format!("one of {} or a bone of the object's skeleton", floats.join(", "))
            },
            "auto_weights gives a skinned mesh whose bones work as vertex groups",
        ))
    }

    fn check_radius(r: Option<f32>, field: &str, def: f32) -> Result<f32, CommandError> {
        let r = r.unwrap_or(def);
        if !(r.is_finite() && r >= 0.0 && super::in_coord_range(r)) {
            return Err(CommandError::invalid_with(field, format!("must be >= 0, got {r}"), "0..=1e9", ""));
        }
        Ok(r)
    }

    /// Adds hair object `name`.
    fn insert_hair(&mut self, tx: &mut Vec<Saved>, name: String, hair: HairObject) -> usize {
        self.save_object(tx, &name);
        self.objects.push(Arc::new(SessionObject {
            name,
            mesh: crate::Mesh::new(),
            skeleton: None,
            selection: super::Selection::empty(),
            modifiers: crate::modifiers::ModifierStack::new(),
            uv0_generated: false,
            pose: None,
            hair: Some(Arc::new(hair)),
            curve: None,
            shape_keys: Vec::new(),
            creature: None,
            hidden: false,
            node: None,
            built: None,
            gen: super::Gen::fresh(),
        }));
        self.objects.len() - 1
    }

    fn hair_result(&self, op: &str, idx: usize) -> CommandResult {
        let o = &self.objects[idx];
        let h = o.hair.as_ref().expect("hair object");
        CommandResult {
            op: op.into(),
            object: Some(o.name.clone()),
            created_objects: vec![o.name.clone()],
            changed_objects: vec![o.name.clone()],
            hair: Some(h.info()),
            curve: None,
            stats: Some(Stats {
                bbox: h.curves.bounding_box().map(super::bbox_info),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[inline(never)]
    pub(super) fn hair_cmd(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        match cmd {
            Command::HairGenerate {
                object,
                name,
                count,
                density,
                seed,
                length,
                length_random,
                points,
                length_group,
                faces,
                tag,
                selected,
                vertex_group,
                density_texture,
                length_texture,
                min_distance,
                radius,
                tip_radius,
            } => {
                let surf = self.hair_surface("object", &object)?;
                let length_map = match &length_group {
                    Some(g) => self.vertex_group(surf, g).map_err(|e| match e {
                        CommandError::InvalidArgument { reason, valid_range, hint, .. } => CommandError::InvalidArgument {
                            field: "length_group".into(),
                            reason,
                            valid_range,
                            hint,
                        },
                        e => e,
                    })?,
                    None => Vec::new(),
                };
                if let Some(n) = &name {
                    self.check_new_name(n)?;
                }
                let mask = MaskArgs {
                    faces: &faces,
                    tag: &tag,
                    selected,
                    vertex_group: &vertex_group,
                    min_distance,
                    texture: &density_texture,
                    texture_field: "density_texture",
                };
                let dist = self.hair_distribute(surf, count, density, DEF_COUNT as u64, seed, &mask)?;
                let length_texture = match &length_texture {
                    Some(t) => Some(self.root_texture(surf, "length_texture", t)?),
                    None => None,
                };
                let length = length.unwrap_or(0.1);
                if !(length.is_finite() && length > 0.0 && super::in_coord_range(length)) {
                    return Err(CommandError::invalid_with(
                        "length",
                        format!("must be > 0, got {length}"),
                        "> 0 and <= 1e9",
                        "strand length in scene units, e.g. 0.02 for short fur, 0.3 for long hair",
                    ));
                }
                let length_random = length_random.unwrap_or(0.0);
                if !(0.0..=1.0).contains(&length_random) {
                    return Err(CommandError::invalid_with(
                        "length_random",
                        format!("must be in 0..=1, got {length_random}"),
                        "0..=1",
                        "0.3 lets lengths vary between 70% and 100% of length",
                    ));
                }
                let points = points.unwrap_or(DEF_POINTS);
                check_points(points)?;
                let r0 = Self::check_radius(radius, "radius", strands::DEFAULT_WIDTH[0])?;
                let r1 = Self::check_radius(tip_radius, "tip_radius", strands::DEFAULT_WIDTH[1])?;
                let surface = Surface::new(&self.objects[surf].mesh);
                let curves = strands::generate(
                    &surface,
                    &GenerateOptions {
                        distribute: dist,
                        length,
                        length_random,
                        points,
                        width: [r0, r1],
                        length_map,
                        length_texture,
                    },
                )
                .map_err(|e| strands_err(op, e))?;
                let mut warnings = Vec::new();
                if curves.is_empty() {
                    warnings.push("no strands were made: raise count or density".to_string());
                }
                let name = name.unwrap_or_else(|| self.unique_name("hair"));
                let surface_name = self.objects[surf].name.clone();
                let idx = self.insert_hair(
                    tx,
                    name,
                    HairObject {
                        curves,
                        kind: HairKind::Guides,
                        surface: Some(surface_name),
                        guides: None,
                    },
                );
                let mut res = self.hair_result(op, idx);
                res.warnings = warnings;
                Ok(res)
            }
            Command::HairInterpolate {
                object,
                name,
                count,
                density,
                seed,
                guides,
                points,
                follow_normal,
                part_by_islands,
                faces,
                tag,
                selected,
                vertex_group,
                density_texture,
                min_distance,
                radius,
                tip_radius,
            } => {
                let gi = self.require(&object)?;
                let Some(gh) = self.objects[gi].hair.clone() else {
                    return Err(CommandError::invalid_with(
                        "object",
                        format!("{object} is a mesh; hair_interpolate needs a guide hair object"),
                        "a hair object from hair_generate",
                        "make guides first: {\"op\":\"hair_generate\",\"object\":\"<mesh>\",\"count\":200}",
                    ));
                };
                let Some(sname) = gh.surface.clone() else {
                    return Err(CommandError::invalid("object", format!("{object} is not attached to a surface")));
                };
                let surf = self.find(&sname).ok_or_else(|| {
                    CommandError::invalid_with(
                        "object",
                        format!("the surface {sname} of {object} no longer exists (deleted or renamed)"),
                        "guides whose surface object exists",
                        "regenerate the guides on the surface",
                    )
                })?;
                let surf = self.hair_surface("object", &self.objects[surf].name.clone())?;
                if let Some(n) = &name {
                    self.check_new_name(n)?;
                }
                let mask = MaskArgs {
                    faces: &faces,
                    tag: &tag,
                    selected,
                    vertex_group: &vertex_group,
                    min_distance,
                    texture: &density_texture,
                    texture_field: "density_texture",
                };
                let def = (gh.curves.len() as u64).saturating_mul(DEF_CHILDREN_PER_GUIDE);
                let dist = self.hair_distribute(surf, count, density, def, seed, &mask)?;
                let k = guides.unwrap_or(4);
                if !(1..=31).contains(&k) {
                    return Err(CommandError::invalid_with(
                        "guides",
                        format!("must be in 1..=31, got {k}"),
                        "1..=31",
                        "4 blends smoothly; 1 copies the nearest guide",
                    ));
                }
                if let Some(p) = points {
                    check_points(p)?;
                }
                // Width blends from the guides unless given.
                let r0 = radius.map(|r| Self::check_radius(Some(r), "radius", 0.0)).transpose()?;
                let r1 = tip_radius.map(|r| Self::check_radius(Some(r), "tip_radius", 0.0)).transpose()?;
                let surface = Surface::new(&self.objects[surf].mesh);
                let curves = strands::interpolate(
                    &gh.curves,
                    &surface,
                    &InterpolateOptions {
                        distribute: dist,
                        guides: k,
                        points,
                        follow_normal: follow_normal.unwrap_or(true),
                        part_by_islands: part_by_islands.unwrap_or(true),
                    },
                )
                .map_err(|e| strands_err(op, e))?;
                let mut curves = curves;
                for w in &mut curves.width {
                    w[0] = r0.unwrap_or(w[0]);
                    w[1] = r1.unwrap_or(w[1]);
                }
                let mut warnings = Vec::new();
                if curves.is_empty() {
                    warnings.push("no children were made: raise count or density".to_string());
                }
                let gname = self.objects[gi].name.clone();
                let name = name.unwrap_or_else(|| self.unique_name(&format!("{gname}_children")));
                let idx = self.insert_hair(
                    tx,
                    name,
                    HairObject {
                        curves,
                        kind: HairKind::Children,
                        surface: Some(sname),
                        guides: Some(gname),
                    },
                );
                let mut res = self.hair_result(op, idx);
                res.warnings = warnings;
                Ok(res)
            }
            _ => unreachable!("hair_cmd gets hair ops"),
        }
    }

    /// Points a hair command would make, from its arguments and the
    /// surface's area only (`None`: not a hair command, or arguments the
    /// command itself rejects).
    pub(super) fn predict_hair_points(&self, cmd: &Command) -> Option<u64> {
        if let Command::HairCurl { object, subdivision, .. } = cmd {
            // Curl subdivides: the object's points after it (they replace
            // its points now).
            let h = self.objects[self.find(object)?].hair.as_ref()?;
            return Some(strands::groom::subdivided_points(&h.curves, subdivision.unwrap_or(1)));
        }
        if let Command::HairStroke { object, brush, count, strand_points, density, .. } = cmd {
            // Brushes that add strands: the object after the stroke (its
            // points now plus the added ones; density adds at most its
            // target count over the whole surface).
            let i = self.find(object)?;
            let h = self.objects[i].hair.as_ref()?;
            // Added strands: generated with strand_points, or interpolated
            // with up to the longest existing strand's count.
            let m = h.curves.max_points().max(strand_points.unwrap_or(DEF_POINTS)) as u64;
            let add = match brush {
                HairBrushArg::Add => count.unwrap_or(100) as u64,
                HairBrushArg::Density => {
                    let surf = self.find(h.surface.as_deref()?)?;
                    let d = (*density)?;
                    if !(d.is_finite() && d > 0.0) {
                        return None;
                    }
                    (super::volume_area(&self.objects[surf].mesh).1 * d as f64).min(u64::MAX as f64) as u64
                }
                _ => return None,
            };
            return Some((h.curves.num_points() as u64).saturating_add(add.saturating_mul(m)));
        }
        let (surf, count, density, def, points) = match cmd {
            Command::HairGenerate {
                object,
                count,
                density,
                points,
                ..
            } => (
                self.find(object)?,
                *count,
                *density,
                DEF_COUNT as u64,
                points.unwrap_or(DEF_POINTS) as u64,
            ),
            Command::HairInterpolate {
                object,
                count,
                density,
                points,
                ..
            } => {
                let h = self.objects[self.find(object)?].hair.as_ref()?;
                let surf = self.find(h.surface.as_deref()?)?;
                let p = points.or(h.curves.uniform_points()).unwrap_or(DEF_POINTS) as u64;
                (
                    surf,
                    *count,
                    *density,
                    (h.curves.len() as u64).saturating_mul(DEF_CHILDREN_PER_GUIDE),
                    p,
                )
            }
            _ => return None,
        };
        let n = match (count, density) {
            (Some(c), _) => c as u64,
            (None, Some(d)) if d.is_finite() && d > 0.0 => {
                let m = &self.objects[surf].mesh;
                let area = super::volume_area(m).1;
                (area * d as f64).min(u64::MAX as f64) as u64
            }
            (None, None) => def,
            _ => return None,
        };
        Some(n.saturating_mul(points))
    }

    /// Refuses mesh-only commands on hair objects (and hair as another
    /// command's operand), so they fail with a clear message instead of
    /// acting on the hair object's empty mesh.
    pub(super) fn check_hair_operands(&self, cmd: &Command) -> Result<(), CommandError> {
        if !self.objects.iter().any(|o| o.hair.is_some() || o.curve.is_some()) {
            return Ok(());
        }
        let op = cmd.op_name();
        if matches!(
            cmd,
            Command::HairGenerate { .. }
                | Command::HairInterpolate { .. }
                | Command::HairTrim { .. }
                | Command::HairSmooth { .. }
                | Command::HairStraighten { .. }
                | Command::HairClump { .. }
                | Command::HairFrizz { .. }
                | Command::HairCurl { .. }
                | Command::HairComb { .. }
                | Command::HairSetAttributes { .. }
                | Command::HairStroke { .. }
                | Command::HairCards { .. }
                | Command::CurveCreate { .. }
                | Command::CurveEdit { .. }
                | Command::CurveToMesh { .. }
                | Command::DeleteObject { .. }
                | Command::RenameObject { .. }
                | Command::SetVisibility { .. }
                | Command::Query { .. }
                | Command::ExportGlb { .. }
                | Command::ExportObj { .. }
                | Command::ExportPly { .. }
                | Command::Export3mf { .. }
                | Command::Parent { .. }
                | Command::Unparent { .. }
                | Command::Collection { .. }
                | Command::SetTransform { .. }
                | Command::SetOrigin { .. }
                | Command::MakeSingleUser { .. }
                | Command::SetLinkedEdit { .. }
                | Command::Scatter { .. }
                | Command::Checkpoint { .. }
                | Command::Restore { .. }
                | Command::DropCheckpoint { .. }
                | Command::ListCheckpoints {}
                | Command::SetLimits { .. }
                | Command::Undo { .. }
                | Command::Redo { .. }
        ) {
            return Ok(());
        }
        // At any depth: placement targets, selectors.
        let names = super::scene_cmd::named_objects(cmd);
        let constrains = matches!(
            cmd,
            Command::ConstraintAdd { .. } | Command::ConstraintSet { .. } | Command::ConstraintBake { .. }
        );
        for (k, n) in names {
            // Their `target` is a joint and `from` an action; what they aim
            // at has its own check (`check_target_objects`).
            if constrains && k != "object" {
                continue;
            }
            if let Some(e) = self.curve_operand_error(op, &k, &n) {
                return Err(e);
            }
            // The fields 0.6.0 looked at; a hair object in any other counted
            // as an empty mesh.
            const KEYS_060: &[&str] = &[
                "object", "objects", "target", "with", "from", "to", "ground", "source", "against", "on",
            ];
            if self.as_060() && !KEYS_060.contains(&k.as_str()) {
                continue;
            }
            if self.find(&n).is_some_and(|i| self.objects[i].hair.is_some()) {
                return Err(CommandError::invalid_with(
                    &k,
                    format!("{n} is a hair object; {op} works on meshes"),
                    "a mesh object",
                    "hair objects take hair_* ops, query, export_glb, rename_object, set_visibility and delete_object",
                ));
            }
        }
        Ok(())
    }
}

fn check_points(p: u32) -> Result<(), CommandError> {
    if !(2..=strands::MAX_POINTS_PER_STRAND).contains(&p) {
        return Err(CommandError::invalid_with(
            "points",
            format!("must be in 2..={}, got {p}", strands::MAX_POINTS_PER_STRAND),
            format!("2..={}", strands::MAX_POINTS_PER_STRAND),
            "8 points suit fur, 16 to 32 long curly hair",
        ));
    }
    Ok(())
}
