//! Grooming commands on hair objects (`meshforge::strands::groom`):
//! `hair_trim`, `hair_smooth`, `hair_straighten`, `hair_clump`,
//! `hair_frizz`, `hair_curl`, `hair_comb`, `hair_set_attributes`. Each edits
//! one hair object in place (one undo step); a face / tag / selection /
//! vertex-group mask on the surface gives each strand a strength from its
//! root.

use super::hair_cmd::{HairObject, MaskArgs};
use super::types::*;
use super::{Saved, Session};
use crate::attr::{AttrData, AttrDomain};
use crate::strands::groom::{self, *};
use crate::strands::{StrandsError, Surface};
use std::sync::Arc;

fn groom_err(op: &str, e: StrandsError) -> CommandError {
    CommandError::OpFailed {
        op: op.into(),
        reason: e.to_string(),
    }
}

fn unit(field: &str, x: Option<f32>, def: f32) -> Result<f32, CommandError> {
    let v = x.unwrap_or(def);
    if !(0.0..=1.0).contains(&v) {
        return Err(CommandError::invalid_with(field, format!("must be in 0..=1, got {v}"), "0..=1", ""));
    }
    Ok(v)
}

fn shape(x: Option<f32>, def: f32) -> Result<f32, CommandError> {
    let v = x.unwrap_or(def);
    if !(-1.0..=1.0).contains(&v) {
        return Err(CommandError::invalid_with(
            "shape",
            format!("must be in -1..=1, got {v}"),
            "-1..=1",
            "as Blender's Shape: 0 acts evenly, 0.5 grows linearly from the root, 1 only at the tip; negative values reverse it",
        ));
    }
    Ok(v)
}

fn dist(field: &str, x: Option<f32>, def: f32) -> Result<f32, CommandError> {
    let v = x.unwrap_or(def);
    if !(v.is_finite() && v >= 0.0 && super::in_coord_range(v)) {
        return Err(CommandError::invalid_with(field, format!("must be >= 0, got {v}"), "0..=1e9", ""));
    }
    Ok(v)
}

impl Session {
    /// Index of hair object `name`.
    fn hair_target(&self, name: &str) -> Result<usize, CommandError> {
        let i = self.require(name)?;
        if self.objects[i].hair.is_none() {
            return Err(CommandError::invalid_with(
                "object",
                format!("{name} is a mesh; this op grooms a hair object"),
                "a hair object (hair_generate, hair_interpolate)",
                "grow hair first: {\"op\":\"hair_generate\",\"object\":\"<mesh>\"}",
            ));
        }
        Ok(i)
    }

    /// The surface of hair object `idx` (mesh index), or an error naming why.
    fn hair_surface_of(&self, idx: usize) -> Result<usize, CommandError> {
        let h = self.objects[idx].hair.as_ref().expect("hair");
        let name = h.surface.clone().unwrap_or_default();
        self.find(&name)
            .filter(|&s| self.objects[s].hair.is_none())
            .ok_or_else(|| {
                CommandError::invalid_with(
                    "object",
                    format!("the surface {name} of {} no longer exists (deleted or renamed)", self.objects[idx].name),
                    "hair whose surface object exists",
                    "drop the mask (faces, tag, selected, vertex_group, field), or regrow the hair",
                )
            })
    }

    /// Per-strand strength from a mask on the surface at each root (empty:
    /// no mask, every strand 1).
    fn strand_weights(&self, idx: usize, mask: &MaskArgs) -> Result<Vec<f32>, CommandError> {
        if mask.faces.is_none() && mask.tag.is_none() && mask.selected != Some(true) && mask.vertex_group.is_none() && mask.texture.is_none() {
            return Ok(Vec::new());
        }
        let surf = self.hair_surface_of(idx)?;
        // The distribute options carry the face mask, vertex weights and
        // texture map.
        let d = self.hair_distribute(surf, Some(0), None, 0, None, mask)?;
        self.strand_weights_from(idx, surf, &d)
    }

    /// Per-strand strength from distribute options' masks (face mask,
    /// vertex weights, texture) at each root of hair object `idx`.
    fn strand_weights_from(&self, idx: usize, surf: usize, d: &crate::strands::DistributeOptions) -> Result<Vec<f32>, CommandError> {
        let h = self.objects[idx].hair.as_ref().expect("hair");
        let m = &self.objects[surf].mesh;
        if h.curves.roots.len() != h.curves.len() {
            return Err(CommandError::invalid("object", "the strands are not attached to the surface; drop the mask"));
        }
        let roots = &h.curves.roots;
        Ok(crate::ops::util::collect(roots.len(), |i| {
                let r = &roots[i];
                if r.verts.iter().any(|&v| v as usize >= m.vertex_slots()) {
                    return 0.0;
                }
                let fw = d
                    .face_mask
                    .as_ref()
                    .map_or(1.0, |fm| if fm.get(r.face as usize).copied().unwrap_or(false) { 1.0 } else { 0.0 });
                let vw = d.vertex_weight.as_ref().map_or(1.0, |w| {
                    (0..3).map(|k| r.bary[k] * w[r.verts[k] as usize].clamp(0.0, 1.0)).sum::<f32>()
                });
                let tw = d.density_texture.as_ref().map_or(1.0, |t| t.value(r));
                fw * vw * tw
            }))
    }

    /// Replaces hair object `idx`'s strands via `f` (one undo step).
    fn edit_hair(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        idx: usize,
        f: impl FnOnce(&mut HairObject) -> Result<(), CommandError>,
    ) -> Result<CommandResult, CommandError> {
        let name = self.objects[idx].name.clone();
        let mut h = (**self.objects[idx].hair.as_ref().expect("hair")).clone();
        f(&mut h)?;
        h.curves.validate().map_err(|e| groom_err(op, e))?;
        self.save_object(tx, &name);
        self.obj_mut(idx).hair = Some(Arc::new(h));
        let o = &self.objects[idx];
        let h = o.hair.as_ref().expect("hair");
        Ok(CommandResult {
            op: op.into(),
            object: Some(name.clone()),
            changed_objects: vec![name],
            hair: Some(h.info()),
            stats: Some(Stats {
                bbox: h.curves.bounding_box().map(super::bbox_info),
                ..Default::default()
            }),
            ..Default::default()
        })
    }

    #[inline(never)]
    pub(super) fn hair_groom_cmd(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        macro_rules! mask {
            ($faces:ident, $tag:ident, $selected:ident, $vg:ident, $tex:ident) => {
                MaskArgs {
                    faces: &$faces,
                    tag: &$tag,
                    selected: $selected,
                    vertex_group: &$vg,
                    min_distance: None,
                    texture: &$tex,
                    texture_field: "texture",
                }
            };
        }
        match cmd {
            Command::HairTrim { object, length, factor, random, seed, faces, tag, selected, vertex_group, texture } => {
                let idx = self.hair_target(&object)?;
                let weight = self.strand_weights(idx, &mask!(faces, tag, selected, vertex_group, texture))?;
                if length.is_some() && factor.is_some() {
                    return Err(CommandError::invalid("factor", "give length or factor, not both"));
                }
                if let Some(l) = length {
                    if !(l.is_finite() && l > 0.0 && super::in_coord_range(l)) {
                        return Err(CommandError::invalid_with("length", format!("must be > 0, got {l}"), "> 0 and <= 1e9", ""));
                    }
                }
                let factor = factor.unwrap_or(1.0);
                if !(factor.is_finite() && factor > 0.0 && factor <= 1e6) {
                    return Err(CommandError::invalid_with("factor", format!("must be > 0, got {factor}"), "0 < factor <= 1e6", "0.5 halves every strand"));
                }
                let o = TrimOptions {
                    length,
                    factor,
                    random: unit("random", random, 0.0)?,
                    seed: seed.unwrap_or(0),
                    weight,
                };
                self.edit_hair(tx, op, idx, |h| groom::trim(&mut h.curves, &o).map_err(|e| groom_err(op, e)))
            }
            Command::HairSmooth { object, amount, iterations, weight, lock_tips, preserve_length, faces, tag, selected, vertex_group, texture } => {
                let idx = self.hair_target(&object)?;
                let sw = self.strand_weights(idx, &mask!(faces, tag, selected, vertex_group, texture))?;
                let it = iterations.unwrap_or(10);
                if it > 1000 {
                    return Err(CommandError::invalid_with("iterations", format!("must be in 0..=1000, got {it}"), "0..=1000", "10 is a gentle smooth"));
                }
                let o = SmoothOptions {
                    amount: unit("amount", amount, 1.0)?,
                    iterations: it,
                    weight: unit("weight", weight, 0.5)?,
                    lock_tips: lock_tips.unwrap_or(false),
                    preserve_length: preserve_length.unwrap_or(true),
                    strand_weight: sw,
                };
                self.edit_hair(tx, op, idx, |h| groom::smooth(&mut h.curves, &o).map_err(|e| groom_err(op, e)))
            }
            Command::HairStraighten { object, amount, shape: sh, preserve_length, mode, faces, tag, selected, vertex_group, texture } => {
                let idx = self.hair_target(&object)?;
                let weight = self.strand_weights(idx, &mask!(faces, tag, selected, vertex_group, texture))?;
                let a = amount.unwrap_or(1.0);
                if !(-1.0..=1.0).contains(&a) {
                    return Err(CommandError::invalid_with("amount", format!("must be in -1..=1, got {a}"), "-1..=1", "negative values push strands away"));
                }
                let o = StraightenOptions {
                    amount: a,
                    shape: shape(sh, 0.0)?,
                    preserve_length: preserve_length.unwrap_or(true),
                    mode: match mode {
                        Some(StraightenArg::Line) => groom::StraightenMode::Line,
                        _ => groom::StraightenMode::Root,
                    },
                    weight,
                };
                self.edit_hair(tx, op, idx, |h| groom::straighten(&mut h.curves, &o).map_err(|e| groom_err(op, e)))
            }
            Command::HairClump { object, guides, guide_distance, factor, shape: sh, tip_spread, seed, preserve_length, faces, tag, selected, vertex_group, texture } => {
                let idx = self.hair_target(&object)?;
                let weight = self.strand_weights(idx, &mask!(faces, tag, selected, vertex_group, texture))?;
                let h = self.objects[idx].hair.clone().expect("hair");
                let o = ClumpOptions {
                    factor: unit("factor", factor, 1.0)?,
                    shape: shape(sh, 0.5)?,
                    tip_spread: dist("tip_spread", tip_spread, 0.0)?,
                    seed: seed.unwrap_or(0),
                    preserve_length: preserve_length.unwrap_or(false),
                    weight,
                };
                if guides.is_some() && guide_distance.is_some() {
                    return Err(CommandError::invalid("guide_distance", "give guides or guide_distance, not both"));
                }
                if let Some(d) = guide_distance {
                    if !(d.is_finite() && d > 0.0 && super::in_coord_range(d)) {
                        return Err(CommandError::invalid_with("guide_distance", format!("must be > 0, got {d}"), "> 0", "about the clump size, e.g. 0.02 on a head"));
                    }
                    let (centres, map) = groom::clump_centres(&h.curves, d, o.seed).map_err(|e| groom_err(op, e))?;
                    let mut cs = crate::strands::Curves::new();
                    for &ci in &centres {
                        cs.positions.extend_from_slice(h.curves.strand(ci as usize));
                        cs.offsets.push(cs.positions.len() as u32);
                    }
                    return self.edit_hair(tx, op, idx, |h| {
                        groom::clump(&mut h.curves, &cs, &map, &o).map_err(|e| groom_err(op, e))
                    });
                }
                let gname = guides.or_else(|| h.guides.clone()).ok_or_else(|| {
                    CommandError::invalid_with(
                        "guides",
                        format!("{object} has no guides to clump onto"),
                        "a hair object whose strands are the clump centres",
                        "give guides or guide_distance, or clump children made by hair_interpolate",
                    )
                })?;
                let gi = self.hair_target(&gname).map_err(|_| {
                    CommandError::invalid("guides", format!("{gname} is not a hair object (or no longer exists)"))
                })?;
                let centres = self.objects[gi].hair.clone().expect("hair");
                // Centre per strand: the stored guide index when it refers to
                // these guides, else the nearest guide root.
                let own = h.guides.as_deref() == Some(gname.as_str())
                    && h.curves.guide_index.len() == h.curves.len()
                    && h.curves.guide_index.iter().all(|&g| (g as usize) < centres.curves.len());
                let map = if own {
                    h.curves.guide_index.clone()
                } else {
                    nearest_roots(&h.curves, &centres.curves)
                };
                self.edit_hair(tx, op, idx, |h| {
                    groom::clump(&mut h.curves, &centres.curves, &map, &o).map_err(|e| groom_err(op, e))
                })
            }
            Command::HairFrizz { object, distance, shape: sh, cumulative, seed, preserve_length, faces, tag, selected, vertex_group, texture } => {
                let idx = self.hair_target(&object)?;
                let weight = self.strand_weights(idx, &mask!(faces, tag, selected, vertex_group, texture))?;
                let o = FrizzOptions {
                    distance: dist("distance", distance, 0.01)?,
                    shape: shape(sh, 0.5)?,
                    cumulative: cumulative.unwrap_or(true),
                    seed: seed.unwrap_or(0),
                    preserve_length: preserve_length.unwrap_or(false),
                    weight,
                };
                self.edit_hair(tx, op, idx, |h| groom::frizz(&mut h.curves, &o).map_err(|e| groom_err(op, e)))
            }
            Command::HairCurl {
                object,
                radius,
                frequency,
                start,
                factor,
                factor_start,
                factor_end,
                subdivision,
                guide_distance,
                random_offset,
                seed,
                faces,
                tag,
                selected,
                vertex_group,
                texture,
            } => {
                let idx = self.hair_target(&object)?;
                let weight = self.strand_weights(idx, &mask!(faces, tag, selected, vertex_group, texture))?;
                let fq = frequency.unwrap_or(10.0);
                if !(fq.is_finite() && fq.abs() <= 1e6) {
                    return Err(CommandError::invalid_with("frequency", format!("must be within ±1e6, got {fq}"), "-1e6..=1e6", "Blender's frequency: 3 x frequency turns per unit length; 10 on 0.1-long hair gives 3 turns"));
                }
                let sub = subdivision.unwrap_or(1);
                if sub > 64 {
                    return Err(CommandError::invalid_with("subdivision", format!("must be in 0..=64, got {sub}"), "0..=64", "1 doubles the points; more gives rounder coils"));
                }
                let fin = |f: &str, x: Option<f32>| -> Result<f32, CommandError> {
                    let v = x.unwrap_or(1.0);
                    if !(v.is_finite() && v.abs() <= 1e3) {
                        return Err(CommandError::invalid_with(f, format!("must be within ±1000, got {v}"), "-1000..=1000", ""));
                    }
                    Ok(v)
                };
                let o = CurlOptions {
                    radius: dist("radius", radius, 0.01)?,
                    frequency: fq,
                    start: unit("start", start, 0.1)?,
                    factor: unit("factor", factor, 1.0)?,
                    factor_start: fin("factor_start", factor_start)?,
                    factor_end: fin("factor_end", factor_end)?,
                    subdivision: sub,
                    random_offset: unit("random_offset", random_offset, 0.25)?,
                    seed: seed.unwrap_or(0),
                    weight,
                };
                let curves = &self.objects[idx].hair.as_ref().expect("hair").curves;
                let n = curves.len();
                // Per strand first (MAX_POINTS_PER_STRAND), then the object;
                // the session total is checked with the budget.
                groom::check_subdivision(curves, sub).map_err(|e| {
                    CommandError::invalid_with("subdivision", e.to_string(), format!("at most {} points per strand after subdividing", crate::strands::MAX_POINTS_PER_STRAND), "lower subdivision, or resample long strands to fewer points first")
                })?;
                let new_points = groom::subdivided_points(curves, sub);
                if new_points > crate::strands::MAX_POINTS {
                    return Err(CommandError::BudgetExceeded {
                        op: op.into(),
                        estimated_faces: new_points,
                        limit: crate::strands::MAX_POINTS,
                        limit_kind: Some("hair_points".into()),
                        field: Some("subdivision".into()),
                        hint: "lower subdivision (estimated_faces counts strand points here)".into(),
                    });
                }
                let (guides, map): (Vec<u32>, Vec<u32>) = match guide_distance {
                    Some(d) => {
                        if !(d.is_finite() && d > 0.0 && super::in_coord_range(d)) {
                            return Err(CommandError::invalid_with("guide_distance", format!("must be > 0, got {d}"), "> 0", "strands within this distance share their guide's curl"));
                        }
                        groom::guide_map(curves, d, o.seed).map_err(|e| groom_err(op, e))?
                    }
                    None => ((0..n as u32).collect(), (0..n as u32).collect()),
                };
                self.edit_hair(tx, op, idx, |h| {
                    h.curves = groom::curl(&h.curves, &map, &guides, &o).map_err(|e| groom_err(op, e))?;
                    Ok(())
                })
            }
            Command::HairComb { object, direction, field, direction_texture, amount, lift, shape: sh, faces, tag, selected, vertex_group, texture } => {
                let idx = self.hair_target(&object)?;
                let weight = self.strand_weights(idx, &mask!(faces, tag, selected, vertex_group, texture))?;
                if direction.is_some() && field.is_some() {
                    return Err(CommandError::invalid("field", "give direction or field, not both"));
                }
                if direction_texture.is_some() && (direction.is_some() || field.is_some()) {
                    return Err(CommandError::invalid(
                        "direction_texture",
                        "give one of direction, field or direction_texture",
                    ));
                }
                let h = self.objects[idx].hair.clone().expect("hair");
                let attached = h.curves.roots.len() == h.curves.len();
                // Surface normals at the roots (when the surface is there).
                let surf = if attached { self.hair_surface_of(idx).ok() } else { None };
                let surface = surf.map(|s| Surface::new(&self.objects[s].mesh));
                let normal: Vec<[f32; 3]> = match &surface {
                    Some(sf) if h.curves.roots.iter().all(|r| sf.root_valid(r)) => {
                        h.curves.roots.iter().map(|r| sf.normal(r)).collect()
                    }
                    _ => Vec::new(),
                };
                let dirs: Vec<[f32; 3]> = match (field, direction_texture) {
                    (_, Some(ft)) => {
                        let s = surf.ok_or_else(|| {
                            CommandError::invalid("direction_texture", format!("{object} is not attached to an existing surface"))
                        })?;
                        let arg = TextureMaskArg { image: ft.image, channel: None, uv: ft.uv, invert: None };
                        let t = self.root_texture(s, "direction_texture", &arg)?;
                        let pos = self.objects[s].mesh.positions();
                        let roots = &h.curves.roots;
                        crate::ops::util::collect(roots.len(), |i| t.flow_direction(&roots[i], pos))
                    }
                    (Some(fname), None) => {
                        let s = surf.ok_or_else(|| {
                            CommandError::invalid("field", format!("{object} is not attached to an existing surface"))
                        })?;
                        let m = &self.objects[s].mesh;
                        let Some(AttrData::Vec3(v)) = m.attr(AttrDomain::Vertex, &fname) else {
                            return Err(CommandError::invalid_with(
                                "field",
                                format!("{} has no vertex vector layer {fname}", self.objects[s].name),
                                "the name of a vertex Vec3 layer of the surface",
                                "or give one direction for every strand",
                            ));
                        };
                        h.curves
                            .roots
                            .iter()
                            .map(|r| {
                                if r.verts.iter().any(|&x| x as usize >= v.len()) {
                                    return [0.0; 3];
                                }
                                std::array::from_fn(|c| (0..3).map(|k| r.bary[k] * v[r.verts[k] as usize][c]).sum())
                            })
                            .collect()
                    }
                    (None, None) => {
                        let d = direction.unwrap_or([0.0, -1.0, 0.0]);
                        if !d.iter().all(|x| x.is_finite()) || d == [0.0; 3] {
                            return Err(CommandError::invalid_with("direction", "must be finite and non-zero", "[x, y, z]", "[0,-1,0] combs downward"));
                        }
                        vec![d]
                    }
                };
                let o = CombOptions {
                    direction: dirs,
                    normal,
                    amount: unit("amount", amount, 1.0)?,
                    lift: unit("lift", lift, 0.2)?,
                    shape: shape(sh, 0.0)?,
                    weight,
                };
                self.edit_hair(tx, op, idx, |h| groom::comb(&mut h.curves, &o).map_err(|e| groom_err(op, e)))
            }
            Command::HairSetAttributes {
                object,
                radius,
                tip_radius,
                melanin,
                melanin_redness,
                color,
                clear_color,
                melanin_variation,
                redness_variation,
                seed,
                faces,
                tag,
                selected,
                vertex_group,
                texture,
            } => {
                let idx = self.hair_target(&object)?;
                let weight = self.strand_weights(idx, &mask!(faces, tag, selected, vertex_group, texture))?;
                let r0 = radius.map(|r| dist("radius", Some(r), 0.0)).transpose()?;
                let r1 = tip_radius.map(|r| dist("tip_radius", Some(r), 0.0)).transpose()?;
                let mel = melanin.map(|x| unit("melanin", Some(x), 0.0)).transpose()?;
                let red = melanin_redness.map(|x| unit("melanin_redness", Some(x), 0.0)).transpose()?;
                let mv = unit("melanin_variation", melanin_variation, 0.0)?;
                let rv = unit("redness_variation", redness_variation, 0.0)?;
                if let Some(c) = color {
                    if !c.iter().all(|x| (0.0..=1.0).contains(x)) {
                        return Err(CommandError::invalid_with("color", "each channel must be in 0..=1", "[r, g, b] linear, 0..=1", ""));
                    }
                }
                if color.is_some() && clear_color == Some(true) {
                    return Err(CommandError::invalid("clear_color", "give color or clear_color, not both"));
                }
                let seed = seed.unwrap_or(0);
                self.edit_hair(tx, op, idx, |h| {
                    let c = &mut h.curves;
                    let n = c.len();
                    // A mask blends: strength w moves a value w of the way
                    // to its new value (a painted width or colour map).
                    let w = |i: usize| weight.get(i).copied().unwrap_or(1.0).clamp(0.0, 1.0);
                    let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
                    if r0.is_some() || r1.is_some() {
                        let cur: Vec<[f32; 2]> = (0..n).map(|i| c.width_of(i)).collect();
                        c.width = (0..n)
                            .map(|i| {
                                let t = [r0.unwrap_or(cur[i][0]), r1.unwrap_or(cur[i][1])];
                                [mix(cur[i][0], t[0], w(i)), mix(cur[i][1], t[1], w(i))]
                            })
                            .collect();
                    }
                    if mel.is_some() || mv > 0.0 {
                        let var = groom::vary(n, 0.5, mv, seed, 51);
                        let cur: Vec<f32> = (0..n).map(|i| c.melanin_of(i)).collect();
                        c.melanin = (0..n)
                            .map(|i| mix(cur[i], (mel.unwrap_or(cur[i]) + var[i] - 0.5).clamp(0.0, 1.0), w(i)))
                            .collect();
                    }
                    if red.is_some() || rv > 0.0 {
                        let var = groom::vary(n, 0.5, rv, seed, 52);
                        let cur: Vec<f32> = (0..n).map(|i| c.melanin_redness_of(i)).collect();
                        c.melanin_redness = (0..n)
                            .map(|i| mix(cur[i], (red.unwrap_or(cur[i]) + var[i] - 0.5).clamp(0.0, 1.0), w(i)))
                            .collect();
                    }
                    if clear_color == Some(true) {
                        c.color.clear();
                    } else if let Some(col) = color {
                        let cur: Vec<[f32; 3]> = (0..n).map(|i| c.color_of(i)).collect();
                        c.color = (0..n)
                            .map(|i| std::array::from_fn(|k| mix(cur[i][k], col[k], w(i))))
                            .collect();
                    }
                    Ok(())
                })
            }
            _ => unreachable!("hair_groom_cmd gets grooming ops"),
        }
    }
}

/// Index of the centre strand whose root is nearest each strand's root.
fn nearest_roots(c: &crate::strands::Curves, centres: &crate::strands::Curves) -> Vec<u32> {
    let roots: Vec<_> = (0..centres.len()).map(|g| centres.strand(g)[0]).collect();
    crate::strands::nearest_indices(&roots, &(0..c.len()).map(|i| c.strand(i)[0]).collect::<Vec<_>>())
}

impl Session {
    /// `hair_stroke`: one brush stroke on a hair object.
    #[inline(never)]
    pub(super) fn hair_stroke_cmd(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        use crate::strands::brush::{self, Brush, Falloff, Stroke};
        let Command::HairStroke {
            object,
            brush: b,
            points,
            surface_points,
            radius,
            falloff,
            strength,
            lift,
            factor,
            length,
            count,
            strand_points,
            iterations,
            density,
            seed,
            paint_group,
            value,
            faces,
            tag,
            selected,
            vertex_group,
            texture,
        } = cmd
        else {
            unreachable!("hair_stroke_cmd gets hair_stroke")
        };
        let mask_args = MaskArgs {
            faces: &faces,
            tag: &tag,
            selected,
            vertex_group: &vertex_group,
            min_distance: None,
            texture: &texture,
            texture_field: "texture",
        };
        let idx = self.hair_target(&object)?;
        let surf = self.hair_surface_of(idx).ok();
        // The stroke line.
        let line: Vec<[f32; 3]> = match (points, surface_points) {
            (Some(_), Some(_)) => {
                return Err(CommandError::invalid("surface_points", "give points or surface_points, not both"));
            }
            (None, None) => {
                return Err(CommandError::invalid_with(
                    "points",
                    "a stroke needs points or surface_points",
                    "[[x, y, z], ...] (1+; one point is a dab)",
                    "points on (or near) the hair's surface, e.g. along the back of a model",
                ));
            }
            (Some(p), None) => p,
            (None, Some(sp)) => {
                let s = surf.ok_or_else(|| {
                    CommandError::invalid("surface_points", format!("the surface of {object} no longer exists"))
                })?;
                let m = &self.objects[s].mesh;
                let mut out = Vec::with_capacity(sp.len());
                for (k, q) in sp.iter().enumerate() {
                    super::select::check_faces(m, &self.objects[s].name, &[q.face])?;
                    let f = crate::FaceId::new(q.face);
                    let vs: Vec<_> = m.face_vertices(f).collect();
                    if q.weights.len() != vs.len() || q.weights.iter().any(|w| !w.is_finite()) {
                        return Err(CommandError::invalid_with(
                            &format!("surface_points[{k}].weights"),
                            format!("face {} has {} corners; give one finite weight per corner", q.face, vs.len()),
                            "one weight per face corner, summing to 1",
                            "",
                        ));
                    }
                    let sum: f32 = q.weights.iter().sum();
                    if sum.is_nan() || sum.abs() <= 1e-12 {
                        return Err(CommandError::invalid(&format!("surface_points[{k}].weights"), "weights sum to 0"));
                    }
                    let mut p = [0.0f32; 3];
                    for (w, v) in q.weights.iter().zip(&vs) {
                        let x = m.position(*v);
                        for c in 0..3 {
                            p[c] += w / sum * x[c];
                        }
                    }
                    out.push(p);
                }
                out
            }
        };
        if line.is_empty() || line.len() > 4096 {
            return Err(CommandError::invalid_with("points", format!("{} points", line.len()), "1..=4096 points", ""));
        }
        if line.iter().flatten().any(|x| !(x.is_finite() && super::in_coord_range(*x))) {
            return Err(CommandError::invalid_with("points", "every coordinate must be finite and within ±1e9", "±1e9", super::COORD_HINT));
        }
        if !(radius.is_finite() && radius > 0.0 && super::in_coord_range(radius)) {
            return Err(CommandError::invalid_with("radius", format!("must be > 0, got {radius}"), "> 0", "the brush radius in scene units, e.g. 0.05"));
        }
        let stroke = Stroke {
            points: line,
            radius,
            falloff: match falloff {
                Some(FalloffArg::Linear) => Falloff::Linear,
                Some(FalloffArg::Constant) => Falloff::Constant,
                _ => Falloff::Smooth,
            },
            strength: unit("strength", strength, 1.0)?,
        };
        let brush = match b {
            HairBrushArg::Comb => Brush::Comb { lift: unit("lift", lift, 0.2)? },
            HairBrushArg::SnakeHook => Brush::SnakeHook,
            HairBrushArg::Slide => Brush::Slide,
            HairBrushArg::Select => {
                let given = [("faces", faces.is_some()), ("tag", tag.is_some()), ("selected", selected == Some(true)), ("vertex_group", vertex_group.is_some()), ("texture", texture.is_some())];
                if let Some((f, _)) = given.iter().find(|g| g.1) {
                    return Err(CommandError::invalid(f, "select paints paint_group; it takes no strand mask"));
                }
                return self.hair_paint_group(tx, op, idx, &object, &stroke, paint_group, value);
            }
            HairBrushArg::GrowShrink => {
                let f = factor.unwrap_or(1.5);
                if !(f.is_finite() && f > 0.0 && f <= 1e3) {
                    return Err(CommandError::invalid_with("factor", format!("must be in 0 < factor <= 1000, got {f}"), "0 < factor <= 1000", "2 doubles lengths under the brush, 0.5 halves them"));
                }
                Brush::GrowShrink { factor: f }
            }
            HairBrushArg::Cut => {
                let l = length.ok_or_else(|| CommandError::invalid("length", "cut needs the length to leave"))?;
                Brush::Cut { length: dist("length", Some(l), 0.0)?.max(f32::MIN_POSITIVE) }
            }
            HairBrushArg::Pinch => Brush::Pinch,
            HairBrushArg::Puff => Brush::Puff,
            HairBrushArg::Smooth => {
                let it = iterations.unwrap_or(5);
                if it > 1000 {
                    return Err(CommandError::invalid_with("iterations", format!("must be in 0..=1000, got {it}"), "0..=1000", ""));
                }
                Brush::Smooth { iterations: it }
            }
            HairBrushArg::Delete => Brush::Delete,
            HairBrushArg::Add => {
                let sp = strand_points.unwrap_or(8);
                if !(2..=crate::strands::MAX_POINTS_PER_STRAND).contains(&sp) {
                    return Err(CommandError::invalid_with("strand_points", format!("must be in 2..=1024, got {sp}"), "2..=1024", ""));
                }
                Brush::Add {
                    count: count.unwrap_or(100),
                    length: dist("length", length, 0.05)?.max(f32::MIN_POSITIVE),
                    points: sp,
                    seed: seed.unwrap_or(0),
                }
            }
            HairBrushArg::Density => {
                let d = density.ok_or_else(|| CommandError::invalid("density", "the density brush needs a target density (roots per unit area)"))?;
                if !(d.is_finite() && d > 0.0) {
                    return Err(CommandError::invalid_with("density", format!("must be > 0, got {d}"), "> 0", ""));
                }
                Brush::Density { density: d, seed: seed.unwrap_or(0) }
            }
        };
        if matches!(brush, Brush::SnakeHook | Brush::Slide) && stroke.points.len() < 2 {
            return Err(CommandError::invalid_with(
                "points",
                format!("{} needs a stroke of 2+ points", if matches!(brush, Brush::Slide) { "slide" } else { "snake_hook" }),
                "[[x, y, z], [x, y, z], ...]",
                "the path to drag along, or for slide its first and last points give the displacement",
            ));
        }
        let has_mask = faces.is_some() || tag.is_some() || selected == Some(true) || vertex_group.is_some() || texture.is_some();
        let mask = if has_mask {
            // New strands (add, density's fill) grow only where the mask
            // allows: the same faces, vertex weights and texture.
            let surf = self.hair_surface_of(idx)?;
            let d = self.hair_distribute(surf, Some(0), None, 0, None, &mask_args)?;
            let strands = self.strand_weights_from(idx, surf, &d)?;
            brush::StrokeMask { strands, faces: d.face_mask, vertex_weight: d.vertex_weight, texture: d.density_texture }
        } else {
            brush::StrokeMask::default()
        };
        let needs_surface = matches!(brush, Brush::Add { .. } | Brush::Density { .. } | Brush::Slide);
        let surface = surf.map(|s| Surface::new(&self.objects[s].mesh));
        if needs_surface && surface.is_none() {
            return Err(CommandError::invalid("object", format!("the surface of {object} no longer exists; add, density and slide need it")));
        }
        let mut report = brush::StrokeReport::default();
        let mut res = self.edit_hair(tx, op, idx, |h| {
            report = brush::stroke_masked(&mut h.curves, surface.as_ref(), &stroke, &brush, &mask).map_err(|e| groom_err(op, e))?;
            Ok(())
        })?;
        if report.touched == 0 && report.added == 0 {
            res.warnings.push("the stroke touched no strands: move it onto the hair or raise radius".into());
        }
        res.stroke = Some(StrokeInfo {
            touched: report.touched,
            added: report.added,
            removed: report.removed,
        });
        Ok(res)
    }

    /// `hair_stroke` `select`: paints the surface's vertex group (one undo
    /// step on the surface object).
    #[allow(clippy::too_many_arguments)]
    fn hair_paint_group(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        idx: usize,
        object: &str,
        stroke: &crate::strands::brush::Stroke,
        group: Option<String>,
        value: Option<f32>,
    ) -> Result<CommandResult, CommandError> {
        let group = group.ok_or_else(|| {
            CommandError::invalid_with("paint_group", "select needs the vertex group to paint", "a vertex group name", "then pass it as vertex_group to other brushes and hair ops")
        })?;
        if group.is_empty() || group.len() > 256 {
            return Err(CommandError::invalid("paint_group", "must be 1..=256 characters"));
        }
        let value = unit("value", value, 1.0)?;
        let surf = self.hair_surface_of(idx)?;
        let sname = self.objects[surf].name.clone();
        let m = &self.objects[surf].mesh;
        let n = m.positions().len();
        let o = &self.objects[surf];
        let is_bone = o.skeleton.as_deref().and_then(|k| self.skeleton(k)).is_some_and(|sk| sk.find(&group).is_some());
        if is_bone && m.attr(AttrDomain::Vertex, &group).is_none() {
            // A new float layer would shadow the bone's skin weights.
            return Err(CommandError::invalid_with(
                "paint_group",
                format!("{group} is a bone of {sname}'s skeleton; painting a layer of that name would hide its skin weights"),
                "a name that is not a bone",
                format!("pick another name, e.g. {group}_sel"),
            ));
        }
        let mut w: Vec<f32> = match m.attr(AttrDomain::Vertex, &group) {
            None => vec![0.0; n],
            Some(AttrData::F32(v)) if v.len() == n => v.clone(),
            Some(_) => {
                return Err(CommandError::invalid_with(
                    "paint_group",
                    format!("{group} on {sname} is not a vertex float layer"),
                    "a new name or a vertex float layer",
                    "",
                ))
            }
        };
        let changed = crate::strands::brush::paint_vertex_weights(m.positions(), stroke, &mut w, value).map_err(|e| groom_err(op, e))?;
        self.save_object(tx, &sname);
        self.obj_mut(surf).mesh.set_attr(AttrDomain::Vertex, &group, AttrData::F32(w)).map_err(|_| groom_err(op, crate::strands::StrandsError::Invalid("vertex count changed".into())))?;
        let mut res = CommandResult {
            op: op.into(),
            object: Some(object.to_string()),
            changed_objects: vec![sname],
            hair: Some(self.objects[idx].hair.as_ref().expect("hair").info()),
            stroke: Some(StrokeInfo { touched: changed, added: 0, removed: 0 }),
            ..Default::default()
        };
        if changed == 0 {
            res.warnings.push("the stroke painted no vertices: move it onto the surface or raise radius".into());
        }
        Ok(res)
    }
}
