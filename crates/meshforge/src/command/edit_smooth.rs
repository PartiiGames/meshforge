//! `smooth` and `shrink_fatten`: position-only edits.

use super::types::*;
use super::{has_normals, in_coord_range, select, strip_normals, Saved, Session, COORD_HINT};
use crate::handles::VertId;
use crate::ops::{shrink_fatten, smooth_vertices, SmoothOptions, MAX_SMOOTH_REPEAT};

impl Session {
    /// The vertices an edit moves: `vertices`, the vertices of `faces`,
    /// else the selection's, else all.
    fn target_vertices(
        &self,
        idx: usize,
        vertices: Option<Vec<u32>>,
        faces: Option<Vec<u32>>,
    ) -> Result<Option<Vec<VertId>>, CommandError> {
        let o = &self.objects[idx];
        let ids = match (faces, vertices) {
            (Some(_), Some(_)) => {
                return Err(CommandError::invalid(
                    "faces",
                    "give faces or vertices, not both",
                ))
            }
            (Some(f), None) => {
                if f.is_empty() {
                    return Err(CommandError::invalid("faces", "must not be empty"));
                }
                select::check_faces(&o.mesh, &o.name, &f)?;
                select::face_vertices(&o.mesh, &f)
            }
            (None, Some(v)) => {
                if v.is_empty() {
                    return Err(CommandError::invalid("vertices", "must not be empty"));
                }
                select::check_vertices(&o.mesh, &o.name, &v)?;
                v
            }
            (None, None) if !o.selection.is_empty() => o.selection.vertex_ids(&o.mesh),
            (None, None) => return Ok(None),
        };
        Ok(Some(ids.into_iter().map(VertId::new).collect()))
    }

    pub(super) fn smooth_cmd(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        match cmd {
            Command::Smooth {
                object,
                vertices,
                faces,
                factor,
                repeat,
                axes,
                preserve_volume,
                pin_boundary,
            } => {
                let idx = self.require(&object)?;
                let factor = factor.unwrap_or(0.5);
                if !(factor.is_finite() && (0.0..=1.0).contains(&factor)) {
                    return Err(CommandError::invalid_with(
                        "factor",
                        format!("must be in 0..=1, got {factor}"),
                        "0..=1",
                        "0.5 moves each vertex half way to its neighbours' mean per pass",
                    ));
                }
                let repeat = repeat.unwrap_or(1);
                if !(1..=MAX_SMOOTH_REPEAT).contains(&repeat) {
                    return Err(CommandError::invalid_with(
                        "repeat",
                        format!("must be in 1..={MAX_SMOOTH_REPEAT}, got {repeat}"),
                        format!("1..={MAX_SMOOTH_REPEAT}"),
                        "5 to 20 passes smooth noise; more flattens detail",
                    ));
                }
                let axes = parse_axes(axes.as_deref())?;
                let ids = self.target_vertices(idx, vertices, faces)?;
                self.save_moving(tx, idx);
                let mesh = &mut self.obj_mut(idx).mesh;
                let r = smooth_vertices(
                    mesh,
                    ids.as_deref(),
                    &SmoothOptions {
                        factor,
                        repeat,
                        axes,
                        preserve_volume,
                        pin_boundary,
                    },
                );
                strip_normals(mesh);
                let mut res = self.base_result(op, idx);
                res.moved_vertices = Some(r.moved);
                res.changed_objects = vec![object];
                if r.moved == 0 {
                    res.warnings.push(
                        "smooth: nothing moved (no chosen vertex has a neighbour, or all are pinned)"
                            .into(),
                    );
                }
                if r.volume_unkept > 0 {
                    res.warnings.push(format!(
                        "smooth: the volume could not be restored on {} of {repeat} passes (the moved part holds too little of it); volume {:.6} -> {:.6}",
                        r.volume_unkept, r.volume_before, r.volume_after
                    ));
                }
                Ok(res)
            }
            Command::ShrinkFatten {
                object,
                distance,
                vertices,
                faces,
                even,
            } => {
                let idx = self.require(&object)?;
                if !(distance.is_finite() && in_coord_range(distance)) {
                    return Err(CommandError::invalid_with(
                        "distance",
                        format!("must be finite and within ±1e9, got {distance}"),
                        "within ±1e9",
                        COORD_HINT,
                    ));
                }
                let ids = self.target_vertices(idx, vertices, faces)?;
                let before = self.objects[idx].mesh.positions().to_vec();
                self.save_moving(tx, idx);
                let mesh = &mut self.obj_mut(idx).mesh;
                let n = shrink_fatten(mesh, ids.as_deref(), distance, even);
                if mesh
                    .positions()
                    .iter()
                    .any(|p| p.iter().any(|x| !(x.is_finite() && in_coord_range(*x))))
                {
                    mesh.positions_mut().copy_from_slice(&before);
                    return Err(CommandError::invalid_with(
                        "distance",
                        "moves vertices beyond ±1e9".to_string(),
                        "a smaller distance",
                        COORD_HINT,
                    ));
                }
                strip_normals(mesh);
                let mut res = self.base_result(op, idx);
                res.moved_vertices = Some(n);
                res.changed_objects = vec![object];
                if n == 0 {
                    res.warnings
                        .push("shrink_fatten: nothing moved (distance 0 or no faces)".into());
                }
                Ok(res)
            }
            _ => unreachable!("smooth_cmd gets smooth or shrink_fatten"),
        }
    }

    /// Saves what a position-only edit changes (the whole object if it
    /// stores normals, which the edit drops).
    fn save_moving(&self, tx: &mut Vec<Saved>, idx: usize) {
        if has_normals(&self.objects[idx].mesh) {
            let name = self.objects[idx].name.clone();
            self.save_object(tx, &name);
        } else {
            self.save_positions(tx, idx);
        }
    }
}

fn parse_axes(a: Option<&str>) -> Result<[bool; 3], CommandError> {
    let Some(s) = a else {
        return Ok([true; 3]);
    };
    let mut out = [false; 3];
    for c in s.chars() {
        match c.to_ascii_lowercase() {
            'x' => out[0] = true,
            'y' => out[1] = true,
            'z' => out[2] = true,
            _ => {
                return Err(CommandError::invalid_with(
                    "axes",
                    format!("must be letters from \"xyz\", got {s:?}"),
                    "\"xyz\", \"xy\", \"z\", ...",
                    "\"xy\" smooths within the floor plane and keeps heights",
                ))
            }
        }
    }
    if out == [false; 3] {
        return Err(CommandError::invalid("axes", "must name at least one axis"));
    }
    Ok(out)
}
