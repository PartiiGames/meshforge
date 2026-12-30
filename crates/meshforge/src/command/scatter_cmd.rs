//! The `scatter` command (see [`crate::ops::scatter`]).

use super::hair_cmd::MaskArgs;
use super::scene_cmd::{ObjectContent, ObjectNode, SharedMesh};
use super::*;
use crate::anim::{quat_mul, Trs};
use crate::ops::scatter::{fill_density, scatter, ScatterOptions};
use crate::scene_graph::{replicate, transform_mesh, Affine, MAX_INSTANCES, SHEAR_TOLERANCE};
use crate::strands::{StrandsError, Surface};

/// A source mesh in its own space, and what its size and turn add to every
/// copy.
struct Source {
    name: String,
    shared: Arc<SharedMesh>,
    lin: Trs,
}

fn pair(field: &str, v: Option<[f32; 2]>, def: [f32; 2], least: f32) -> Result<[f32; 2], CommandError> {
    let v = v.unwrap_or(def);
    if v.iter().any(|x| !(x.is_finite() && *x >= least && in_coord_range(*x))) || v[0] > v[1] {
        return Err(CommandError::invalid_with(
            field,
            format!("must be [min, max] with min <= max, got [{}, {}]", v[0], v[1]),
            "[min, max]",
            "give the same number twice for no variation",
        ));
    }
    Ok(v)
}

impl Session {
    #[inline(never)]
    pub(super) fn scatter(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::Scatter {
            objects, on, weights, name, count, density, min_distance, seed, faces, tag, selected,
            vertex_group, align_normal, spin_deg, tilt_deg, scale, offset, output,
        } = cmd
        else {
            unreachable!("dispatched on Scatter")
        };
        let src = self.name_list("objects", &objects)?;
        let surf = self.require(&on)?;
        if src.contains(&surf) {
            return Err(CommandError::invalid_with(
                "objects",
                format!("'{on}' is the surface; it cannot be scattered on itself"),
                "other objects",
                "duplicate it first",
            ));
        }
        if self.objects[surf].hair.is_some() || self.objects[surf].mesh.num_faces() == 0 {
            return Err(CommandError::invalid_with("on", format!("'{on}' has no faces"), "a mesh object", ""));
        }
        let weights = weights.unwrap_or_default();
        if !weights.is_empty()
            && (weights.len() != src.len()
                || weights.iter().any(|w| !(w.is_finite() && *w >= 0.0))
                || weights.iter().all(|&w| w == 0.0))
        {
            return Err(CommandError::invalid_with(
                "weights",
                format!("must be {} numbers >= 0, not all 0 (one per object)", src.len()),
                "one number >= 0 per object",
                "",
            ));
        }
        // Only a distance: fill the surface.
        let density = match (count, density, min_distance) {
            (None, None, Some(r)) if r.is_finite() && r > 0.0 => Some(fill_density(r)),
            (None, None, _) => {
                return Err(CommandError::invalid_with(
                    "count",
                    "say how many: count, density or min_distance",
                    "one of count, density, min_distance",
                    "count 200; or density 4 (per square unit); or min_distance 0.5",
                ))
            }
            (_, d, _) => d,
        };
        let mask = MaskArgs {
            faces: &faces,
            tag: &tag,
            selected,
            vertex_group: &vertex_group,
            min_distance,
            texture: &None,
            texture_field: "",
        };
        let place = self.hair_distribute(surf, count, density, 0, seed, &mask)?;
        let align = align_normal.unwrap_or(1.0);
        if !(0.0..=1.0).contains(&align) {
            return Err(CommandError::invalid_with("align_normal", format!("must be in 0..=1, got {align}"), "0..=1", "0 keeps copies upright, 1 stands them on the surface"));
        }
        let offset = finite_in("offset", offset.unwrap_or(0.0))?;
        let opts = ScatterOptions {
            align_normal: align,
            spin_deg: pair("spin_deg", spin_deg, [0.0, 360.0], -1e9)?,
            tilt_deg: pair("tilt_deg", tilt_deg, [0.0, 0.0], -1e9)?,
            scale: pair("scale", scale, [1.0, 1.0], 1e-6)?,
            offset,
            weights: if weights.is_empty() { vec![1.0; src.len()] } else { weights },
        };
        let to_err = |e: StrandsError| match e {
            StrandsError::EmptySurface => CommandError::invalid_with(
                "on",
                format!("'{on}' has no area left to scatter on (check faces, tag, selected and vertex_group)"),
                "a surface with area",
                "",
            ),
            StrandsError::Invalid(reason) => CommandError::OpFailed { op: op.into(), reason },
        };
        // The number of copies is known before any is placed.
        let n = Surface::new(&self.objects[surf].mesh).root_count(&place).map_err(to_err)?;
        // Poisson candidates are thinned: a full plane keeps at most
        // 2/sqrt(3) of 4 per distance squared.
        if n > MAX_INSTANCES as u64 * if min_distance.is_some() { 4 } else { 1 } {
            return Err(CommandError::invalid_with(
                if count.is_some() { "count" } else if min_distance.is_some() { "min_distance" } else { "density" },
                format!("asks for {n} copies, over the limit of {MAX_INSTANCES}"),
                format!("at most {MAX_INSTANCES} copies"),
                "lower the count or density, or raise min_distance",
            ));
        }
        let points = scatter(&self.objects[surf].mesh, &place, &opts).map_err(to_err)?;
        if points.len() > MAX_INSTANCES {
            return Err(CommandError::invalid("min_distance", format!("leaves {} copies, over the limit of {MAX_INSTANCES}", points.len())));
        }
        let mut warnings = Vec::new();
        if points.is_empty() {
            return Err(CommandError::invalid_with(
                if count.is_some() { "count" } else { "density" },
                "gives no copies on this surface",
                "at least one copy",
                "raise the density or give a count",
            ));
        }
        let real = output == Some(ScatterOutput::Mesh);
        if real {
            let per: Vec<u64> = src.iter().map(|&i| self.object_faces(i)).collect();
            let faces = points.iter().map(|p| per[p.variant as usize]).fold(0, u64::saturating_add);
            self.check_budget_faces(op, faces, Some("output"), "scatter fewer copies, or use output \"instances\", which stores the mesh once")?;
        }
        let several = src.len() > 1;
        let base = match &name {
            Some(n) => {
                if real || !several {
                    self.check_new_name(n)?;
                }
                n.clone()
            }
            None => self.unique_name("scatter"),
        };
        let mut sources = Vec::new();
        for &i in &src {
            sources.push(self.scatter_source(tx, i, real, &mut warnings)?);
        }
        let mut sets: Vec<Vec<Trs>> = vec![Vec::new(); sources.len()];
        for p in &points {
            let l = &sources[p.variant as usize].lin;
            let s = p.trs.scale[0];
            sets[p.variant as usize].push(Trs {
                translation: p.trs.translation,
                rotation: quat_mul(p.trs.rotation, l.rotation),
                scale: l.scale.map(|x| x * s),
            });
        }
        let mut made = Vec::new();
        if real {
            let parts: Vec<Mesh> = sources
                .iter()
                .zip(&sets)
                .filter(|(_, items)| !items.is_empty())
                .map(|(s, items)| {
                    let xs: Vec<Affine> = items.iter().map(Affine::from_trs).collect();
                    replicate(&s.shared.mesh, &xs).ok_or_else(|| CommandError::OpFailed {
                        op: op.into(),
                        reason: "the copies do not fit one mesh".into(),
                    })
                })
                .collect::<Result<_, _>>()?;
            let generated = sources.iter().all(|s| s.shared.uv0_generated);
            let mesh = if parts.len() == 1 {
                parts.into_iter().next().expect("one part")
            } else {
                crate::ops::join_meshes(&parts.iter().collect::<Vec<_>>()).map_err(|e| {
                    CommandError::OpFailed { op: op.into(), reason: e.to_string() }
                })?
            };
            self.insert_object(tx, base.clone(), mesh, None);
            let last = self.objects.len() - 1;
            self.obj_mut(last).uv0_generated = generated;
            made.push(base);
        } else {
            for (s, items) in sources.iter().zip(sets) {
                if items.is_empty() {
                    warnings.push(format!("'{}' got no copies", s.name));
                    continue;
                }
                let n = if several { self.unique_name(&format!("{base}/{}", s.name)) } else { base.clone() };
                self.insert_object(tx, n.clone(), Mesh::default(), None);
                let last = self.objects.len() - 1;
                self.obj_mut(last).node = Some(Box::new(ObjectNode {
                    content: ObjectContent::Linked {
                        shared: Arc::clone(&s.shared),
                        items: Some(Arc::new(items)),
                        on_edit: LinkedEdit::All,
                    },
                    ..Default::default()
                }));
                made.push(n);
            }
        }
        let first = self.require(&made[0])?;
        let mut res = self.base_result(op, first);
        res.instances = Some(points.len());
        res.warnings = warnings;
        res.changed_objects = made.clone();
        res.created_objects = made;
        Ok(res)
    }

    /// Faces of what export writes for object `i`.
    fn object_faces(&self, i: usize) -> u64 {
        let o = &self.objects[i];
        if o.shared().is_some() {
            o.world_faces()
        } else {
            o.evaluated_view().topology().num_faces() as u64
        }
    }

    /// The mesh to copy for source `i`: shared with it when it can be (it
    /// then becomes a linked object), else a copy of what it exports.
    fn scatter_source(
        &mut self,
        tx: &mut Vec<Saved>,
        i: usize,
        real: bool,
        warnings: &mut Vec<String>,
    ) -> Result<Source, CommandError> {
        let o = &self.objects[i];
        let name = o.name.clone();
        let faces = o.shared().map_or(o.mesh.num_faces(), |(s, _)| s.mesh.num_faces());
        if o.hair.is_some() || faces == 0 {
            return Err(CommandError::invalid_with(
                "objects",
                format!("'{name}' has no faces to copy"),
                "mesh objects",
                "",
            ));
        }
        if matches!(o.shared(), Some((_, Some(_)))) {
            return Err(CommandError::invalid_with(
                "objects",
                format!("'{name}' is itself a set of instances"),
                "a mesh object",
                "scatter its source, or make_single_user first",
            ));
        }
        let frame = o.frame();
        let plain = o.modifiers.is_empty() && o.skeleton.is_none() && o.shape_keys.is_empty() && o.pose.is_none();
        // Copies stand on the source's origin; geometry far from it lands
        // beside its point.
        if o.node().is_none() {
            if let Some(b) = o.mesh.bounding_box() {
                let half = b.size().map(|s| s * 0.5);
                let c = b.center();
                if [0, 2].iter().any(|&k| c[k].abs() > half[k] + 1e-4) {
                    warnings.push(format!(
                        "'{name}' stands beside its origin (0, 0, 0), so its copies stand beside their points; set_origin {{\"object\":\"{name}\",\"to\":\"bottom\"}} first to stand them on it"
                    ));
                }
            }
        }
        let (lin, err) = Affine { t: [0.0; 3], ..frame }.decompose();
        let shared = if plain && !real {
            // The source's edits change its copies.
            self.link_for_all(tx, i);
            self.share_mesh(tx, i, LinkedEdit::All)?
        } else {
            let mut mesh = if o.shared().is_some() {
                o.world_mesh("scatter", self.max_faces())?.into_owned()
            } else {
                o.evaluated_view().into_mesh()
            };
            let uv0_generated = o.uv0_generated || o.shared().is_some_and(|(s, _)| s.uv0_generated);
            mesh.clear_skin_weights();
            let keys: Vec<String> = mesh
                .attr_names(AttrDomain::Vertex)
                .filter(|n| n.starts_with(crate::shape_keys::LAYER_PREFIX))
                .map(str::to_string)
                .collect();
            for k in keys {
                mesh.remove_attr(AttrDomain::Vertex, &k);
            }
            transform_mesh(&mut mesh, &super::scene_cmd::inverse_of(&name, &frame)?);
            if !plain && !real {
                warnings.push(format!(
                    "'{name}' has modifiers, a skin or shape keys: the copies use its mesh as it is now and will not follow edits of it"
                ));
            }
            Arc::new(SharedMesh { mesh, uv0_generated })
        };
        if err > SHEAR_TOLERANCE {
            warnings.push(format!("'{name}' is sheared; its copies are not"));
        }
        Ok(Source { name, shared, lin })
    }
}

fn finite_in(field: &str, x: f32) -> Result<f32, CommandError> {
    if x.is_finite() && in_coord_range(x) {
        Ok(x)
    } else {
        Err(CommandError::invalid_with(field, format!("must be within ±1e9, got {x}"), "-1e9..=1e9", COORD_HINT))
    }
}
