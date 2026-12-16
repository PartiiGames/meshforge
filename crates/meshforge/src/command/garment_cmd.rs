//! `garment`: a garment sewn from a pattern (`tshirt`) around a form, or
//! the built-in dress form itself (`dress_form`), as a new object.

use super::*;
use crate::attr::{AttrData, AttrDomain, UV0};
use crate::ops::garment::{dress_form, dress_form_with_arms, tshirt, TshirtParams};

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

impl Session {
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
        };
        let name = match name {
            Some(n) => {
                self.check_new_name(n)?;
                n.clone()
            }
            None => self.unique_name(base),
        };
        let mut warning = Vec::new();
        let (mesh, info, tags) = match kind {
            GarmentKindArg::DressForm => {
                if form.is_some() || tshirt_fields_set(cmd) {
                    return Err(CommandError::invalid(
                        "kind",
                        "dress_form takes only name and arms: the T-shirt sizes and form are for kind tshirt",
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
            GarmentKindArg::Tshirt => {
                if arms.is_some() {
                    return Err(CommandError::invalid(
                        "arms",
                        "arms is for kind dress_form: a tshirt fits its form's arms, if it has any",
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
        Ok(res)
    }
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
        return false;
    };
    target_vertices.is_some()
        || fit.is_some()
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
