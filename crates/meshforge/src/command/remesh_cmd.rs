//! `voxel_remesh` and `skin_mesh`: meshes rebuilt or grown by
//! [`crate::ops::voxel_remesh`] and [`crate::ops::skin_mesh`].

use super::edit_ops::OpOutcome;
use super::types::*;
use super::{Saved, Session};
use crate::mesh::Remap;
use crate::modifiers::remesh::{closed_warning, narrowed_warning};
use crate::ops::{skin_mesh, voxel_remesh, SkinParams, VoxelRemeshError, VoxelRemeshOptions};

/// A `skin_mesh` command's skeleton.
pub(super) fn skin_params(
    points: &[[f32; 3]],
    edges: &Option<Vec<[u32; 2]>>,
    radius: Option<f32>,
    radii: &Option<Vec<f32>>,
    even: Option<bool>,
) -> SkinParams {
    SkinParams {
        points: points.to_vec(),
        edges: edges.clone(),
        radius: radius.unwrap_or(0.25),
        radii: radii.clone(),
        even: even.unwrap_or(true),
    }
}

impl Session {
    pub(super) fn remesh_cmd(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        match cmd {
            Command::VoxelRemesh {
                object,
                voxel_size,
                adaptivity,
                project,
            } => {
                let idx = self.require(&object)?;
                let mut o = VoxelRemeshOptions::new(voxel_size);
                o.adaptivity = adaptivity.unwrap_or(0.0);
                o.project = project.unwrap_or(false);
                // What the session has left, or as many as the object has now.
                let now = self.objects[idx].mesh.num_faces() as u64;
                let left = (self.max_total_faces() + now).saturating_sub(self.total_faces());
                let limit = self.max_faces().min(left.max(now));
                o.max_faces = Some(limit.min(usize::MAX as u64) as usize);
                self.run_edit(tx, op, idx, |m| {
                    let (new, r) = voxel_remesh(m, &o).map_err(|e| remesh_error(op, e))?;
                    let mut warnings = Vec::new();
                    if r.closed_loops > 0 {
                        warnings.push(closed_warning(r.closed_loops));
                    }
                    if r.dropped_uvs > 0 {
                        warnings.push(
                            "voxel_remesh: the UVs belonged to the old topology and were removed; run uv_unwrap (and bake from a copy kept before the remesh)"
                                .to_string(),
                        );
                    }
                    let remap = Remap {
                        vertices: vec![u32::MAX; m.vertex_slots()],
                        halfedges: Vec::new(),
                        faces: vec![u32::MAX; m.face_slots()],
                    };
                    *m = new;
                    Ok(OpOutcome {
                        remap: Some(remap),
                        warnings,
                        ..Default::default()
                    })
                })
            }
            Command::SkinMesh {
                name,
                points,
                edges,
                radius,
                radii,
                even,
                skeleton,
            } => {
                if let Some(n) = &name {
                    self.check_new_name(n)?;
                }
                if let Some(s) = &skeleton {
                    self.check_new_skeleton("skeleton", s)?;
                }
                let p = skin_params(&points, &edges, radius, &radii, even);
                let out = skin_mesh(&p, skeleton.is_some())
                    .map_err(|e| CommandError::invalid(e.field, e.reason))?;
                let name = name.unwrap_or_else(|| self.unique_name("skin"));
                let mut info = None;
                if let (Some(s), Some(sk)) = (&skeleton, out.skeleton) {
                    info = Some(SkeletonInfo {
                        name: s.clone(),
                        joints: sk.len(),
                        tips: Vec::new(),
                    });
                    self.add_skeleton(tx, s, sk);
                }
                self.insert_object(tx, name.clone(), out.mesh, skeleton);
                let new = self.objects.len() - 1;
                let mut res = self.base_result(op, new);
                res.created_objects = vec![name.clone()];
                res.changed_objects = vec![name];
                res.skeleton = info;
                if !out.narrowed.is_empty() {
                    res.warnings.push(narrowed_warning(&out.narrowed));
                }
                Ok(res)
            }
            _ => unreachable!("remesh_cmd gets voxel_remesh or skin_mesh"),
        }
    }
}

fn remesh_error(op: &str, e: VoxelRemeshError) -> CommandError {
    match e {
        VoxelRemeshError::TooManyFaces {
            faces,
            limit,
            voxel_size,
        } => CommandError::BudgetExceeded {
            op: op.into(),
            estimated_faces: faces,
            limit: limit as u64,
            limit_kind: Some("object".into()),
            field: Some("voxel_size".into()),
            hint: format!(
                "use a voxel_size of at least {voxel_size}, or raise max_faces with set_limits"
            ),
        },
        e => match e.field() {
            Some(f) => {
                let hint = match &e {
                    VoxelRemeshError::BadVoxelSize(_) => {
                        "the edge length of the new quads in scene units, e.g. a fiftieth of the object's size"
                    }
                    VoxelRemeshError::Empty { open_loops } if *open_loops > 0 => {
                        "run solidify first, or use a smaller voxel_size"
                    }
                    VoxelRemeshError::Empty { .. } => "use a smaller voxel_size",
                    VoxelRemeshError::BadAdaptivity(_) => "0 keeps the even quads",
                    _ => "use a larger voxel_size",
                };
                let valid = match f {
                    "adaptivity" => "0..=1",
                    _ => "a number > 0",
                };
                CommandError::invalid_with(f, e.to_string(), valid, hint)
            }
            None => super::edit_ops::failed(op, e),
        },
    }
}
