//! `dissolve` and `limited_dissolve`.

use super::edit_ops::OpOutcome;
use super::types::*;
use super::{select, Domain, Saved, Session};
use crate::handles::{FaceId, VertId};
use crate::ops::{
    dissolve_edges, dissolve_faces, dissolve_verts_at, limited_dissolve_with, Delimit, DissolveResult,
};

fn outcome(r: DissolveResult, what: &str) -> OpOutcome {
    let mut warnings = Vec::new();
    if r.skipped > 0 {
        warnings.push(format!(
            "dissolve: {} {what} left as they were (a group whose outline is not one loop, e.g. a ring around a hole; a vertex where separate groups of faces touch; or a face that would keep fewer than 3 corners)",
            r.skipped
        ));
    }
    if r.faces.is_empty() && r.removed_vertices == 0 {
        warnings.push("dissolve: nothing changed".into());
    }
    OpOutcome {
        select_faces: Some(r.faces),
        warnings,
        ..Default::default()
    }
}

impl Session {
    pub(super) fn dissolve_cmd(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        match cmd {
            Command::Dissolve {
                object,
                faces,
                edges,
                vertices,
            } => {
                let idx = self.require(&object)?;
                let given =
                    faces.is_some() as u8 + edges.is_some() as u8 + vertices.is_some() as u8;
                if given > 1 {
                    return Err(CommandError::invalid_with(
                        "faces",
                        "give one of faces, edges, vertices",
                        "one of faces, edges, vertices",
                        "run dissolve once per kind",
                    ));
                }
                let o = &self.objects[idx];
                if let Some(es) = edges {
                    if es.is_empty() {
                        return Err(CommandError::invalid("edges", "must not be empty"));
                    }
                    let mut ids = Vec::with_capacity(es.len());
                    for e in es {
                        select::check_vertices(&o.mesh, &o.name, &e)?;
                        let h = o
                            .mesh
                            .find_halfedge(VertId::new(e[0]), VertId::new(e[1]))
                            .ok_or_else(|| CommandError::EdgeNotFound {
                                object: o.name.clone(),
                                edge: e,
                            })?;
                        ids.push(h.edge());
                    }
                    return self.run_edit(tx, op, idx, |m| {
                        Ok(outcome(dissolve_edges(m, &ids), "edges"))
                    });
                }
                let use_verts = vertices.is_some()
                    || (faces.is_none()
                        && o.selection.domain == Domain::Vertices
                        && !o.selection.is_empty());
                if use_verts {
                    let vs = match vertices {
                        Some(v) => {
                            if v.is_empty() {
                                return Err(CommandError::invalid("vertices", "must not be empty"));
                            }
                            select::check_vertices(&o.mesh, &o.name, &v)?;
                            v
                        }
                        None => o.selection.vertex_ids(&o.mesh),
                    };
                    let vs: Vec<VertId> = vs.into_iter().map(VertId::new).collect();
                    // 0.6.0 left the vertices on open borders.
                    let borders = !self.as_060();
                    return self.run_edit(tx, op, idx, |m| {
                        Ok(outcome(dissolve_verts_at(m, &vs, borders), "vertices"))
                    });
                }
                let fs: Vec<FaceId> = self
                    .resolve_faces(idx, faces)?
                    .into_iter()
                    .map(FaceId::new)
                    .collect();
                self.run_edit(tx, op, idx, |m| {
                    Ok(outcome(dissolve_faces(m, &fs), "face groups"))
                })
            }
            Command::LimitedDissolve {
                object,
                angle_deg,
                delimit,
            } => {
                let idx = self.require(&object)?;
                let a = angle_deg.unwrap_or(5.0);
                if !(a.is_finite() && (0.0..=180.0).contains(&a)) {
                    return Err(CommandError::invalid_with(
                        "angle_deg",
                        format!("must be in 0..=180, got {a}"),
                        "0..=180",
                        "5 merges faces that are flat to within 5 degrees",
                    ));
                }
                let mut keep = Delimit::default();
                for d in delimit.unwrap_or_default() {
                    match d {
                        // Neighbours in a mesh here always agree.
                        DissolveDelimit::Normal => {}
                        DissolveDelimit::Material => keep.material = true,
                        DissolveDelimit::Seam => keep.seam = true,
                        DissolveDelimit::Sharp => keep.sharp = true,
                        DissolveDelimit::Uv => keep.uv = true,
                    }
                }
                self.run_edit(tx, op, idx, |m| {
                    let r = limited_dissolve_with(m, a.to_radians(), &keep);
                    Ok(outcome(DissolveResult { skipped: 0, ..r }, "regions"))
                })
            }
            _ => unreachable!("dissolve_cmd gets dissolve or limited_dissolve"),
        }
    }
}
