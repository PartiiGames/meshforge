//! Slides (`edge_slide`, `vertex_slide`) and `transform`'s proportional
//! falloff.

use super::types::*;
use super::{finite3, select, strip_normals, uv_cmd, Domain, Saved, Session};
use crate::handles::{HalfEdgeId, VertId};
use crate::math::{dot, length, normalize, sub, Vec3};
use crate::ops::{
    edge_slide, proportional_transform, proportional_weights, vertex_slide, EdgeSlideOptions,
    SlideError, SlideResult, VertexSlideOptions, WeightedTransform,
};

/// Largest `factor` of a slide (either sign).
const MAX_SLIDE_FACTOR: f32 = 1000.0;

/// Warning of a proportional move of a whole object.
pub(super) const WHOLE_PROPORTIONAL: &str = "transform: the whole object moved, so proportional had no vertices around to take along (it works with faces, vertices or a selection)";

/// The radius of a proportional move.
pub(super) fn proportional_radius(p: &Proportional) -> Result<f32, CommandError> {
    let radius = p.radius.unwrap_or(1.0);
    if !(radius.is_finite() && radius > 0.0 && super::in_coord_range(radius)) {
        return Err(CommandError::invalid_with(
            "proportional.radius",
            format!("must be > 0 and at most 1e9, got {radius}"),
            "> 0",
            "the distance at which the influence reaches 0",
        ));
    }
    Ok(radius)
}

/// A non-zero finite direction within the coordinate limit.
pub(super) fn direction(field: &str, v: Vec3, hint: &str) -> Result<Vec3, CommandError> {
    let v = finite3(field, v)?;
    if length(v) <= 1e-20 {
        return Err(CommandError::invalid_with(
            field,
            "must not be [0, 0, 0]",
            "a non-zero vector",
            hint,
        ));
    }
    Ok(v)
}

fn slide_factor(f: f32) -> Result<f32, CommandError> {
    if f.is_finite() && f.abs() <= MAX_SLIDE_FACTOR {
        return Ok(f);
    }
    Err(CommandError::invalid_with(
        "factor",
        format!("must be in -1000..=1000, got {f}"),
        "-1000..=1000",
        "0.5 slides half way to the neighbour, 1 onto it",
    ))
}

fn slide_error(e: SlideError, field: &str) -> CommandError {
    match e {
        SlideError::Branch(v) => CommandError::invalid_with(
            field,
            format!("more than two of the edges meet at vertex {}", v.raw()),
            "edges forming chains or loops that do not cross",
            "slide one loop at a time",
        ),
        SlideError::TwoTargets(v) => CommandError::invalid_with(
            field,
            format!("vertex {} is given twice with different ends", v.raw()),
            "one edge per vertex",
            "keep one of them",
        ),
        e => CommandError::invalid(field, e.to_string()),
    }
}

/// Vertex-id pairs as half-edges from the first to the second vertex.
fn half_edges(o: &super::SessionObject, es: &[[u32; 2]]) -> Result<Vec<HalfEdgeId>, CommandError> {
    es.iter()
        .map(|e| {
            select::check_vertices(&o.mesh, &o.name, e)?;
            o.mesh
                .find_halfedge(VertId::new(e[0]), VertId::new(e[1]))
                .ok_or_else(|| CommandError::EdgeNotFound {
                    object: o.name.clone(),
                    edge: *e,
                })
        })
        .collect()
}

impl Session {
    fn slide_result(
        &mut self,
        op: &str,
        idx: usize,
        object: String,
        r: SlideResult,
        factor: f32,
    ) -> CommandResult {
        strip_normals(&mut self.obj_mut(idx).mesh);
        let mut res = self.base_result(op, idx);
        res.moved_vertices = Some(r.moved.len());
        res.changed_objects = vec![object];
        if r.fixed > 0 {
            res.warnings.push(format!(
                "{op}: {} vertices have nothing to slide along on that side (an open border) and stayed; use the other sign",
                r.fixed
            ));
        } else if r.moved.is_empty() {
            res.warnings.push(if factor == 0.0 {
                format!("{op}: factor is 0; nothing moved")
            } else {
                format!("{op}: nothing moved (clamp keeps vertices on their edges; clamp: false slides past them)")
            });
        }
        res
    }

    #[inline(never)]
    pub(super) fn slide_cmd(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        match cmd {
            Command::EdgeSlide {
                object,
                edges,
                factor,
                even,
                flipped,
                clamp,
                toward,
                correct_uv,
            } => {
                let idx = self.require(&object)?;
                let factor = slide_factor(factor)?;
                let toward = toward
                    .map(|t| direction("toward", t, "e.g. [0, 1, 0]: positive slides up"))
                    .transpose()?;
                if flipped && !even {
                    return Err(CommandError::invalid_with(
                        "flipped",
                        "only applies with even",
                        "even: true",
                        "negate factor to slide the other way",
                    ));
                }
                let o = &self.objects[idx];
                let hs: Vec<HalfEdgeId> = match edges {
                    Some(es) => {
                        if es.is_empty() {
                            return Err(CommandError::invalid("edges", "must not be empty"));
                        }
                        half_edges(o, &es)?
                    }
                    None => {
                        let hs: Vec<HalfEdgeId> = uv_cmd::selection_edges(&o.mesh, &o.selection)
                            .into_iter()
                            .map(|e| e.halfedge(0))
                            .collect();
                        if hs.is_empty() {
                            return Err(CommandError::invalid_with(
                                "edges",
                                "no edges given and the selection has none",
                                "vertex-id pairs, or a selection with edges",
                                "a face selection slides its border, a vertex selection the edges between its vertices",
                            ));
                        }
                        hs
                    }
                };
                let opts = EdgeSlideOptions {
                    factor,
                    even,
                    flip: flipped,
                    clamp: clamp.unwrap_or(true),
                    toward,
                    carry_data: correct_uv.unwrap_or(true),
                };
                self.save_object(tx, &object);
                let r = edge_slide(&mut self.obj_mut(idx).mesh, &hs, &opts)
                    .map_err(|e| slide_error(e, "edges"))?;
                Ok(self.slide_result(op, idx, object, r, factor))
            }
            Command::VertexSlide {
                object,
                vertices,
                edges,
                toward,
                factor,
                even,
                clamp,
                correct_uv,
            } => {
                let idx = self.require(&object)?;
                let factor = slide_factor(factor)?;
                let o = &self.objects[idx];
                let (targets, field) = match (edges, toward) {
                    (Some(_), Some(_)) => {
                        return Err(CommandError::invalid(
                            "toward",
                            "give edges (each vertex and where it goes) or toward, not both",
                        ))
                    }
                    (Some(_), None) if vertices.is_some() => {
                        return Err(CommandError::invalid(
                            "vertices",
                            "give edges or vertices, not both (an edge's first vertex slides)",
                        ))
                    }
                    (Some(es), None) => {
                        if es.is_empty() {
                            return Err(CommandError::invalid("edges", "must not be empty"));
                        }
                        half_edges(o, &es)?;
                        let t: Vec<(VertId, VertId)> = es
                            .iter()
                            .map(|e| (VertId::new(e[0]), VertId::new(e[1])))
                            .collect();
                        (t, "edges")
                    }
                    (None, None) => {
                        return Err(CommandError::invalid_with(
                            "toward",
                            "say where the vertices slide",
                            "a direction, or edges as [vertex, end] pairs",
                            "e.g. [0, 1, 0]: each vertex takes its edge pointing most upwards",
                        ))
                    }
                    (None, Some(t)) => {
                        let t = normalize(direction("toward", t, "e.g. [0, 1, 0] for up")?);
                        let vs = match vertices {
                            Some(v) if v.is_empty() => {
                                return Err(CommandError::invalid("vertices", "must not be empty"))
                            }
                            Some(v) => {
                                select::check_vertices(&o.mesh, &o.name, &v)?;
                                v
                            }
                            None if o.selection.is_empty() => {
                                return Err(CommandError::EmptySelection {
                                    object: o.name.clone(),
                                    needed: Domain::Vertices,
                                    current: o.selection.domain,
                                })
                            }
                            None => o.selection.vertex_ids(&o.mesh),
                        };
                        let m = &o.mesh;
                        let mut out = Vec::with_capacity(vs.len());
                        for v in vs {
                            let v = VertId::new(v);
                            let p = m.position(v);
                            let mut best: Option<(f32, VertId)> = None;
                            for w in m.vertex_neighbors(v) {
                                let d = dot(normalize(sub(m.position(w), p)), t);
                                if best.is_none_or(|b| d > b.0 || (d == b.0 && w < b.1)) {
                                    best = Some((d, w));
                                }
                            }
                            match best {
                                Some((_, w)) => out.push((v, w)),
                                None => {
                                    return Err(CommandError::invalid(
                                        "vertices",
                                        format!("vertex {} has no edges to slide along", v.raw()),
                                    ))
                                }
                            }
                        }
                        (out, "vertices")
                    }
                };
                let opts = VertexSlideOptions {
                    factor,
                    even,
                    clamp: clamp.unwrap_or(true),
                    carry_data: correct_uv.unwrap_or(true),
                };
                self.save_object(tx, &object);
                let r = vertex_slide(&mut self.obj_mut(idx).mesh, &targets, &opts)
                    .map_err(|e| slide_error(e, field))?;
                Ok(self.slide_result(op, idx, object, r, factor))
            }
            _ => unreachable!("slide_cmd gets edge_slide or vertex_slide"),
        }
    }

    /// `transform` with a proportional falloff: moves `verts` fully and the
    /// vertices around them by weight. Returns how many moved.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn transform_proportional(
        &mut self,
        tx: &mut Vec<Saved>,
        idx: usize,
        verts: &[u32],
        p: &Proportional,
        pivot: Vec3,
        scale: Vec3,
        rotate_deg: Vec3,
        translate: Vec3,
    ) -> Result<usize, CommandError> {
        let radius = proportional_radius(p)?;
        let vs: Vec<VertId> = verts.iter().map(|&v| VertId::new(v)).collect();
        let falloff = p.falloff.unwrap_or_default().into();
        let w = proportional_weights(&self.objects[idx].mesh, &vs, radius, falloff, p.connected);
        let t = WeightedTransform {
            pivot,
            scale,
            rotate_deg,
            translate,
        };
        let m = &self.objects[idx].mesh;
        if crate::shape_keys::has_offsets(m) || super::has_normals(m) {
            let name = self.objects[idx].name.clone();
            self.save_object(tx, &name);
        } else {
            self.save_positions(tx, idx);
        }
        let mesh = &mut self.obj_mut(idx).mesh;
        proportional_transform(mesh, &w, &t);
        strip_normals(mesh);
        Ok(w.len())
    }
}
