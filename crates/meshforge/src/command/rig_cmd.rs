//! Rigging commands: `create_skeleton`, `auto_weights` (bone heat,
//! `meshforge::weights::auto_weights_with`) and `transfer_weights`
//! (`meshforge::weights::transfer_weights_prepared`), so an agent can
//! re-rig a model after editing it without leaving the session.
//!
//! Weights are solved on the live vertices of each object's cage mesh (the
//! modifier stack carries them to the evaluated mesh), written as the
//! mesh's skin weights, and the object is bound to the skeleton by name;
//! `export_glb` writes the skin.

use super::types::*;
use super::{NamedSkeleton, Saved, Session};
use crate::math::mat4_from_trs;
#[cfg(feature = "weights")]
use crate::math::Point3;
#[cfg(feature = "weights")]
use crate::Mesh;
use crate::Skeleton;
use std::collections::HashMap;

/// Most joints `create_skeleton` accepts (tips included).
pub const MAX_JOINTS: usize = 1024;

const JOINT_EXAMPLE: &str = r#"{"name":"upper","head":[0,0,0],"tail":[0,1,0]}"#;

/// A skeleton from inline joints: identity-rotation binds at each head,
/// plus a `<name>_end` tip at the tail of each leaf that has one.
pub(super) fn skeleton_from_joints(
    field: &str,
    joints: &[JointArg],
) -> Result<(Skeleton, Vec<String>), CommandError> {
    let bad = |reason: String, hint: &str| {
        CommandError::invalid_with(
            field,
            reason,
            format!("1..={MAX_JOINTS} joints {{name, parent?, head, tail?}}, parents first"),
            hint,
        )
    };
    if joints.is_empty() {
        return Err(bad(
            "must list at least one joint".into(),
            &format!("e.g. [{JOINT_EXAMPLE}]"),
        ));
    }
    if joints.len() > MAX_JOINTS {
        return Err(bad(
            format!("{} joints is over {MAX_JOINTS}", joints.len()),
            "use fewer joints",
        ));
    }
    let mut index: HashMap<&str, usize> = HashMap::with_capacity(joints.len());
    for (i, j) in joints.iter().enumerate() {
        if j.name.trim().is_empty() {
            return Err(bad(
                format!("joint {i} has an empty name"),
                "give every joint a unique name",
            ));
        }
        if index.insert(j.name.as_str(), i).is_some() {
            return Err(bad(
                format!("joint name '{}' is used twice", j.name),
                "give every joint a unique name",
            ));
        }
    }
    let mut skel = Skeleton::new();
    let mut has_child = vec![false; joints.len()];
    for (i, j) in joints.iter().enumerate() {
        let finite = |p: &[f32; 3]| p.iter().all(|x| x.is_finite());
        if !finite(&j.head) || j.tail.as_ref().is_some_and(|t| !finite(t)) {
            return Err(bad(
                format!("joint '{}' has a non-finite head or tail", j.name),
                "positions are [x, y, z] numbers",
            ));
        }
        if j.tail == Some(j.head) {
            return Err(bad(
                format!(
                    "joint '{}' has its tail at its head (a zero-length bone)",
                    j.name
                ),
                "put the tail where the bone ends, or omit it",
            ));
        }
        let parent = match &j.parent {
            None => None,
            Some(p) => match index.get(p.as_str()).copied() {
                Some(k) if k == i => {
                    return Err(bad(
                        format!("joint '{p}' is its own parent"),
                        "parent names another joint, listed earlier; omit it for a root",
                    ))
                }
                Some(k) if k < i => {
                    if joints[k].head == j.head {
                        return Err(bad(
                            format!(
                                "joint '{}' sits at its parent '{p}''s head (a zero-length bone)",
                                j.name
                            ),
                            "move the child's head to where the parent bone ends",
                        ));
                    }
                    has_child[k] = true;
                    Some(k as u16)
                }
                Some(_) => {
                    return Err(bad(
                        format!(
                            "joint '{}' has parent '{p}', which is listed after it",
                            j.name
                        ),
                        "list every parent before its children",
                    ))
                }
                None => {
                    return Err(bad(
                        format!("joint '{}' has parent '{p}', which is not a joint", j.name),
                        "parent names a joint listed earlier; omit it for a root",
                    ))
                }
            },
        };
        let bind = mat4_from_trs(j.head, [0.0, 0.0, 0.0, 1.0], [1.0; 3]);
        skel.add_bone(&j.name, parent, bind)
            .map_err(|e| bad(e.to_string(), "list every parent before its children"))?;
    }
    let mut tips = Vec::new();
    for (i, j) in joints.iter().enumerate() {
        let Some(t) = j.tail else { continue };
        if has_child[i] || j.name.to_ascii_lowercase().ends_with("_end") {
            continue;
        }
        let tip = format!("{}_end", j.name);
        if skel.find(&tip).is_some() {
            return Err(bad(
                format!(
                    "joint '{}' needs a tip joint '{tip}', but that name is taken",
                    j.name
                ),
                &format!("rename '{tip}', or drop the tail of '{}'", j.name),
            ));
        }
        let bind = mat4_from_trs(t, [0.0, 0.0, 0.0, 1.0], [1.0; 3]);
        skel.add_bone(&tip, Some(i as u16), bind)
            .map_err(|e| bad(e.to_string(), ""))?;
        tips.push(tip);
    }
    if skel.len() > MAX_JOINTS {
        return Err(bad(
            format!("{} joints (with tips) is over {MAX_JOINTS}", skel.len()),
            "use fewer joints, or drop some tails",
        ));
    }
    Ok((skel, tips))
}

/// Largest `auto_weights` / `transfer_weights` job: live vertices times
/// joints that can take weight (the heat solve does one sparse solve per
/// such joint). About 500k vertices with 130 joints, or 65k with 1024.
pub const MAX_WEIGHTS_WORK: u64 = 1 << 26;

/// Joints of `skel` that can take weight (all of them without the weights
/// feature, where the op is refused anyway).
#[cfg(feature = "weights")]
fn deforming_joints(skel: &Skeleton) -> u64 {
    use crate::weights::skeleton_roles::role_from_name;
    use crate::weights::JointRole;
    skel.bones
        .iter()
        .filter(|b| role_from_name(&b.name) != JointRole::NonDeform)
        .count() as u64
}

#[cfg(not(feature = "weights"))]
fn deforming_joints(skel: &Skeleton) -> u64 {
    skel.len() as u64
}

/// Joints whose names mark them as helpers that never take weight (`root`,
/// `ik_*`, `socket_*`, `*weapon*`), not counting tips.
#[cfg(feature = "weights")]
fn helper_joints(skel: &Skeleton) -> Vec<String> {
    use crate::weights::skeleton_roles::{is_tip_name, role_from_name};
    use crate::weights::JointRole;
    skel.bones
        .iter()
        .filter(|b| role_from_name(&b.name) == JointRole::NonDeform && !is_tip_name(&b.name))
        .map(|b| b.name.clone())
        .collect()
}

#[cfg(not(feature = "weights"))]
fn helper_joints(_: &Skeleton) -> Vec<String> {
    Vec::new()
}

/// User joints whose names read as tip markers (`*_end`, `*end`,
/// `*Hand*Index4`): the weights treat them as tips, so they take no weight.
/// Tips `create_skeleton` added itself are not listed.
#[cfg(feature = "weights")]
fn tip_named_joints(joints: &[JointArg]) -> Vec<String> {
    use crate::weights::skeleton_roles::is_tip_name;
    joints
        .iter()
        .filter(|j| is_tip_name(&j.name))
        .map(|j| j.name.clone())
        .collect()
}

#[cfg(not(feature = "weights"))]
fn tip_named_joints(_: &[JointArg]) -> Vec<String> {
    Vec::new()
}

fn tip_warning(names: &[String]) -> Option<String> {
    (!names.is_empty()).then(|| {
        format!(
            "joint(s) {} are named like tip markers (ending in end, or a hand finger 4) and take no weight; rename them (e.g. without \"end\") if they should move the mesh",
            names.join(", ")
        )
    })
}

fn helper_warning(names: &[String]) -> Option<String> {
    (!names.is_empty()).then(|| {
        format!(
            "joint(s) {} take no weight: names like root, ik_*, socket_* mark helper joints; rename a joint that should move the mesh",
            names.join(", ")
        )
    })
}

/// Live vertices and triangles of `m`, compacted: `(positions, indices,
/// slot -> row or u32::MAX)`.
#[cfg(feature = "weights")]
fn live_soup(m: &Mesh) -> (Vec<Point3>, Vec<u32>, Vec<u32>) {
    let mut map = vec![u32::MAX; m.vertex_slots()];
    let mut pos = Vec::with_capacity(m.num_vertices());
    for v in m.vertices() {
        map[v.index()] = pos.len() as u32;
        pos.push(m.positions()[v.index()]);
    }
    let tri = m
        .to_triangles()
        .into_iter()
        .flatten()
        .map(|i| map[i as usize])
        .collect();
    (pos, tri, map)
}

/// Skin weights for every slot of `m` from rows of its live vertices.
#[cfg(feature = "weights")]
fn to_skin(
    map: &[u32],
    rows: &[crate::weights::Influences4],
) -> Result<crate::SkinWeights, CommandError> {
    let mut j = vec![[0u16; 4]; map.len()];
    let mut w = vec![[0f32; 4]; map.len()];
    for (s, &r) in map.iter().enumerate() {
        if let Some(row) = rows.get(r as usize) {
            j[s] = row.0;
            w[s] = row.1;
        }
    }
    crate::SkinWeights::from_fixed(&j, &w).map_err(|e| CommandError::Internal {
        reason: format!("the solved weights do not fit the mesh: {e}"),
    })
}

/// Counts over the live vertices of `meshes` (all bound to `skel`).
#[cfg(feature = "weights")]
fn skin_info(skel_name: &str, skel: &Skeleton, objs: &[(&str, &Mesh)]) -> SkinInfo {
    let mut info = SkinInfo {
        skeleton: skel_name.into(),
        objects: objs.len(),
        joints: skel.len(),
        ..Default::default()
    };
    let mut used = vec![false; skel.len()];
    let mut dominant = vec![0usize; skel.len()];
    let mut detail = SkinDetail::default();
    for (name, m) in objs {
        let w = m.skin_weights();
        for v in m.vertices() {
            info.vertices += 1;
            let inf = w.map_or(&[][..], |w| w.get(v.index()));
            let live: Vec<_> = inf.iter().filter(|x| x.weight > 0.0).collect();
            if live.is_empty() {
                info.unweighted += 1;
                continue;
            }
            info.weighted += 1;
            info.max_influences = info.max_influences.max(live.len());
            for x in &live {
                if let Some(u) = used.get_mut(x.bone as usize) {
                    *u = true;
                }
            }
            let top = live
                .iter()
                .max_by(|a, b| a.weight.total_cmp(&b.weight).then(b.bone.cmp(&a.bone)))
                .map_or(0, |x| x.bone as usize);
            if let Some(d) = dominant.get_mut(top) {
                *d += 1;
            }
        }
        detail.objects.push(SkinObjectDetail {
            name: (*name).into(),
            vertices: m.num_vertices(),
            ..Default::default()
        });
    }
    info.joints_used = used.iter().filter(|&&u| u).count();
    detail.dominant = skel
        .bones
        .iter()
        .zip(dominant)
        .filter(|(_, n)| *n > 0)
        .map(|(b, n)| JointCount {
            joint: b.name.clone(),
            vertices: n,
        })
        .collect();
    info.detail = Some(detail);
    info
}

#[cfg(feature = "weights")]
fn unweighted_warning(info: &SkinInfo) -> Option<String> {
    (info.unweighted > 0).then(|| {
        format!(
            "{} of {} vertices got no weight and will not follow the skeleton; check that the skeleton lies inside the mesh",
            info.unweighted, info.vertices
        )
    })
}

#[cfg(feature = "weights")]
fn weights_err(op: &str, e: crate::weights::WeightsError) -> CommandError {
    use crate::weights::WeightsError;
    match e {
        WeightsError::NoDeformingJoints => CommandError::invalid_with(
            "skeleton",
            "no joint of the skeleton can take weight",
            "at least one joint not named root, ik_*, socket_* or *_end",
            "add joints along the parts that should move (give each a parent and a head inside the mesh)",
        ),
        WeightsError::PositionTooLarge(_) | WeightsError::JointTooLarge(_) => {
            CommandError::invalid_with(
                "positions",
                e.to_string(),
                format!(
                    "mesh and joint coordinates within ±{:e}",
                    crate::weights::MAX_COORDINATE
                ),
                "move or scale the mesh and skeleton nearer the origin",
            )
        }
        e => CommandError::OpFailed {
            op: op.into(),
            reason: e.to_string(),
        },
    }
}

impl Session {
    /// The weights budget (from [`super::budget`]'s check, before
    /// dispatch): live vertices x deforming joints over [`MAX_WEIGHTS_WORK`]
    /// is `budget_exceeded` with `limit_kind` `"weights"`. Unknown names
    /// and bad joints are left to dispatch, which reports them.
    pub(super) fn check_weights_work(&self, cmd: &Command) -> Result<(), CommandError> {
        let (verts, joints): (u64, u64) = match cmd {
            Command::AutoWeights {
                objects,
                skeleton,
                joints,
                ..
            } => {
                let v = objects
                    .iter()
                    .filter_map(|n| self.object(n))
                    .map(|o| o.mesh.num_vertices() as u64)
                    .sum();
                let j = match (joints, skeleton) {
                    (Some(j), _) => match skeleton_from_joints("joints", j) {
                        Ok((s, _)) => deforming_joints(&s),
                        Err(_) => return Ok(()),
                    },
                    (None, Some(n)) => self.skeleton(n).map_or(0, deforming_joints),
                    (None, None) if self.skeletons.len() == 1 => {
                        deforming_joints(&self.skeletons[0].skeleton)
                    }
                    (None, None) => 0,
                };
                (v, j)
            }
            Command::TransferWeights { object, from, .. } => {
                let v = self
                    .object(object)
                    .map_or(0, |o| o.mesh.num_vertices() as u64);
                let j = self
                    .object(from)
                    .and_then(|o| o.skeleton.as_deref())
                    .and_then(|n| self.skeleton(n))
                    .map_or(0, deforming_joints);
                (v, j)
            }
            _ => return Ok(()),
        };
        let work = verts.saturating_mul(joints);
        if work <= MAX_WEIGHTS_WORK {
            return Ok(());
        }
        Err(CommandError::BudgetExceeded {
            op: cmd.op_name().into(),
            estimated_faces: work,
            limit: MAX_WEIGHTS_WORK,
            limit_kind: Some("weights".into()),
            field: Some("objects".into()),
            hint: format!(
                "{verts} vertices x {joints} deforming joints is too much work for one call; decimate the mesh (decimate) or weight against a rig with fewer joints"
            ),
        })
    }

    /// Clears object `i`'s pose (undoably) when it is about to be bound to
    /// a skeleton other than the one the pose names joints of, and says so.
    #[cfg(feature = "weights")]
    fn drop_pose_for_new_skeleton(
        &mut self,
        tx: &mut Vec<Saved>,
        i: usize,
        skel_name: &str,
    ) -> Option<String> {
        let o = &self.objects[i];
        if o.pose.is_none() || o.skeleton.as_deref() == Some(skel_name) {
            return None;
        }
        let name = o.name.clone();
        tx.push(Saved::Pose {
            name: name.clone(),
            pose: o.pose.clone(),
        });
        self.obj_mut(i).pose = None;
        Some(format!(
            "'{name}' was posed on another skeleton; it is in bind pose now (pose it again with joints of '{skel_name}')"
        ))
    }

    /// Adds a skeleton (undoable). `name` is checked by the caller.
    pub(super) fn add_skeleton(&mut self, tx: &mut Vec<Saved>, name: &str, skeleton: Skeleton) {
        tx.push(Saved::Skeleton {
            name: name.into(),
            index: self.skeletons.len(),
            state: None,
        });
        self.skeletons.push(NamedSkeleton {
            name: name.into(),
            skeleton,
        });
    }

    pub(super) fn check_new_skeleton(&self, field: &str, name: &str) -> Result<(), CommandError> {
        if name.trim().is_empty() {
            return Err(CommandError::invalid(field, "must not be empty"));
        }
        if self.find_skeleton(name).is_some() {
            return Err(CommandError::invalid_with(
                field,
                format!("a skeleton named '{name}' already exists"),
                "a new skeleton name",
                format!("pick another name, or use the existing one by name (auto_weights \"skeleton\":\"{name}\" without joints)"),
            ));
        }
        Ok(())
    }

    #[cfg(feature = "weights")]
    fn skeleton_names(&self) -> String {
        if self.skeletons.is_empty() {
            "the session has no skeletons".into()
        } else {
            let n: Vec<&str> = self.skeletons.iter().map(|s| s.name.as_str()).collect();
            format!("skeletons: {}", n.join(", "))
        }
    }

    pub(super) fn create_skeleton(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        name: String,
        joints: Vec<JointArg>,
    ) -> Result<CommandResult, CommandError> {
        self.check_new_skeleton("name", &name)?;
        let (skel, tips) = skeleton_from_joints("joints", &joints)?;
        let mut res = CommandResult {
            op: op.into(),
            skeleton: Some(SkeletonInfo {
                name: name.clone(),
                joints: skel.len(),
                tips,
            }),
            ..Default::default()
        };
        res.warnings.extend(helper_warning(&helper_joints(&skel)));
        res.warnings.extend(tip_warning(&tip_named_joints(&joints)));
        self.add_skeleton(tx, &name, skel);
        Ok(res)
    }

    #[cfg(feature = "weights")]
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn auto_weights(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        objects: Vec<String>,
        skeleton: Option<String>,
        joints: Option<Vec<JointArg>>,
        profile: Option<WeightsProfile>,
        shoulder_style: Option<ShoulderStyleArg>,
    ) -> Result<CommandResult, CommandError> {
        use crate::weights::{auto_weights_with, AutoWeightsOptions, ShoulderStyle, TriMeshRef};
        if objects.is_empty() {
            return Err(CommandError::invalid_with(
                "objects",
                "must name at least one object",
                "object names",
                "e.g. \"objects\":[\"body\"]",
            ));
        }
        let mut idxs = Vec::with_capacity(objects.len());
        for (k, n) in objects.iter().enumerate() {
            if objects[..k].contains(n) {
                return Err(CommandError::invalid(
                    "objects",
                    format!("'{n}' is listed twice"),
                ));
            }
            let i = self.require(n)?;
            if self.objects[i].mesh.num_faces() == 0 {
                return Err(CommandError::invalid_with(
                    "objects",
                    format!("'{n}' has no faces to weight"),
                    "objects with faces",
                    "leave it out of objects",
                ));
            }
            idxs.push(i);
        }
        let mut res = CommandResult {
            op: op.into(),
            ..Default::default()
        };
        // The skeleton: new from joints, or one in the session.
        let (skel_name, skel, new_skel) = match (joints, skeleton) {
            (Some(j), name) => {
                let name = name.unwrap_or_else(|| self.unique_skeleton_name("skeleton"));
                self.check_new_skeleton("skeleton", &name)?;
                let (s, tips) = skeleton_from_joints("joints", &j)?;
                res.skeleton = Some(SkeletonInfo {
                    name: name.clone(),
                    joints: s.len(),
                    tips,
                });
                res.warnings.extend(helper_warning(&helper_joints(&s)));
                res.warnings.extend(tip_warning(&tip_named_joints(&j)));
                (name, s, true)
            }
            (None, Some(name)) => match self.skeleton(&name) {
                Some(s) => (name, s.clone(), false),
                None => {
                    return Err(CommandError::invalid_with(
                        "skeleton",
                        format!("no skeleton named '{name}'; {}", self.skeleton_names()),
                        "a skeleton in the session, or joints to make one",
                        "import a rigged .glb (import_gltf keeps its skeleton), make one with create_skeleton, or pass \"joints\" inline",
                    ))
                }
            },
            (None, None) if self.skeletons.len() == 1 => {
                let s = &self.skeletons[0];
                (s.name.clone(), s.skeleton.clone(), false)
            }
            (None, None) => {
                return Err(CommandError::invalid_with(
                    "skeleton",
                    format!("say which skeleton to use; {}", self.skeleton_names()),
                    "a skeleton name, or joints",
                    "pass \"skeleton\":NAME, or inline \"joints\":[{\"name\",\"parent\",\"head\",\"tail\"},...]",
                ))
            }
        };
        if skel.len() > MAX_JOINTS {
            return Err(CommandError::invalid_with(
                "skeleton",
                format!("'{skel_name}' has {} joints, over {MAX_JOINTS}", skel.len()),
                format!("at most {MAX_JOINTS} joints"),
                "weight against a smaller rig (drop helper and tip joints before import)",
            ));
        }
        let mut opts = match profile.unwrap_or(WeightsProfile::Default) {
            WeightsProfile::Default => AutoWeightsOptions::default(),
            WeightsProfile::CorrectivesRuntime => AutoWeightsOptions::for_correctives_runtime(),
            WeightsProfile::Hlab => AutoWeightsOptions::hlab(),
        };
        if shoulder_style == Some(ShoulderStyleArg::Correctives) {
            opts.shoulder_style = ShoulderStyle::Correctives;
        }
        // One triangle soup of every object's live vertices.
        let (mut pos, mut tri) = (Vec::new(), Vec::new());
        let mut parts = Vec::with_capacity(idxs.len());
        for &i in &idxs {
            let (p, t, map) = live_soup(&self.objects[i].mesh);
            let off = pos.len() as u32;
            parts.push((off as usize, map));
            pos.extend_from_slice(&p);
            tri.extend(t.into_iter().map(|x| x + off));
        }
        let out = auto_weights_with(&TriMeshRef::new(&pos, &tri), &skel, &opts)
            .map_err(|e| weights_err(op, e))?;
        if new_skel {
            self.add_skeleton(tx, &skel_name, skel.clone());
        }
        for (&i, (off, map)) in idxs.iter().zip(&parts) {
            let name = self.objects[i].name.clone();
            self.save_object(tx, &name);
            res.warnings
                .extend(self.drop_pose_for_new_skeleton(tx, i, &skel_name));
            let rows = &out.weights[*off..];
            let w = to_skin(map, rows)?;
            let o = self.obj_mut(i);
            if o.mesh.set_skin_weights(w).is_err() {
                return Err(CommandError::Internal {
                    reason: "skin weight count does not match the vertex slots".into(),
                });
            }
            o.skeleton = Some(skel_name.clone());
            res.changed_objects.push(name);
        }
        let objs: Vec<(&str, &Mesh)> = idxs
            .iter()
            .map(|&i| (self.objects[i].name.as_str(), &self.objects[i].mesh))
            .collect();
        let mut info = skin_info(&skel_name, &skel, &objs);
        if let Some(d) = info.detail.as_mut() {
            d.fallback_used = out.report.fallback_used;
        }
        res.warnings.extend(out.report.warnings.iter().cloned());
        res.warnings.extend(unweighted_warning(&info));
        res.skin = Some(info);
        if idxs.len() == 1 {
            res.object = Some(self.objects[idxs[0]].name.clone());
        }
        Ok(res)
    }

    #[cfg(feature = "weights")]
    #[inline(never)]
    pub(super) fn transfer_weights(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        from: String,
        exclude_joints: Option<Vec<String>>,
    ) -> Result<CommandResult, CommandError> {
        use crate::weights::{
            transfer_weights_prepared, SkinnedMeshRef, TransferOptions, TransferSource, TriMeshRef,
        };
        let di = self.require(&object)?;
        let si = self.require(&from)?;
        if di == si {
            return Err(CommandError::invalid_with(
                "from",
                "the source and the target are the same object",
                "another, skinned object",
                "to re-weight one object, use auto_weights",
            ));
        }
        let src = &self.objects[si];
        let (Some(skel_name), Some(sw)) = (src.skeleton.clone(), src.mesh.skin_weights()) else {
            return Err(CommandError::invalid_with(
                "from",
                format!("'{from}' is not skinned"),
                "a skinned object (auto_weights, or an imported rigged .glb)",
                format!("weight it first: {{\"op\":\"auto_weights\",\"objects\":[\"{from}\"],\"skeleton\":\"SKELETON\"}}"),
            ));
        };
        let Some(skel) = self.skeleton(&skel_name).cloned() else {
            return Err(CommandError::Internal {
                reason: format!("'{from}' is bound to a missing skeleton '{skel_name}'"),
            });
        };
        if self.objects[di].mesh.num_faces() == 0 {
            return Err(CommandError::invalid(
                "object",
                format!("'{object}' has no faces to weight"),
            ));
        }
        let mut opts = TransferOptions::default();
        let mut res = CommandResult {
            op: op.into(),
            object: Some(object.clone()),
            ..Default::default()
        };
        for p in exclude_joints.iter().flatten() {
            let hits: Vec<u16> = skel
                .bones
                .iter()
                .enumerate()
                .filter(|(_, b)| !p.is_empty() && b.name.starts_with(p.as_str()))
                .map(|(i, _)| i as u16)
                .collect();
            if hits.is_empty() {
                let names: Vec<&str> = skel.bones.iter().map(|b| b.name.as_str()).collect();
                return Err(CommandError::invalid_with(
                    "exclude_joints",
                    format!("'{p}' matches no joint of '{skel_name}'"),
                    "joint name prefixes",
                    format!("joints are: {}", names.join(", ")),
                ));
            }
            opts.exclude_joints.extend(hits);
        }
        // The source: live vertices with their weights.
        let (spos, stri, smap) = live_soup(&src.mesh);
        let (j4, w4) = sw.to_fixed4();
        let mut srows = vec![([0u16; 4], [0f32; 4]); spos.len()];
        let mut src_unweighted = 0;
        for (s, &r) in smap.iter().enumerate() {
            if let Some(row) = srows.get_mut(r as usize) {
                *row = (j4[s], w4[s]);
                if w4[s].iter().all(|&x| x <= 0.0) {
                    src_unweighted += 1;
                }
            }
        }
        if src_unweighted > 0 {
            res.warnings.push(format!(
                "'{from}' has {src_unweighted} unweighted vertices (made after it was weighted?); re-run auto_weights on it for a clean source"
            ));
        }
        let prep = TransferSource::new(&SkinnedMeshRef {
            mesh: TriMeshRef::new(&spos, &stri),
            weights: &srows,
        })
        .map_err(|e| weights_err(op, e))?;
        let (dpos, dtri, dmap) = live_soup(&self.objects[di].mesh);
        let (out, st) = transfer_weights_prepared(&prep, &TriMeshRef::new(&dpos, &dtri), &opts)
            .map_err(|e| weights_err(op, e))?;
        self.save_object(tx, &object);
        res.warnings
            .extend(self.drop_pose_for_new_skeleton(tx, di, &skel_name));
        let w = to_skin(&dmap, &out.weights)?;
        let o = self.obj_mut(di);
        if o.mesh.set_skin_weights(w).is_err() {
            return Err(CommandError::Internal {
                reason: "skin weight count does not match the vertex slots".into(),
            });
        }
        o.skeleton = Some(skel_name.clone());
        res.changed_objects.push(object.clone());
        let mut info = skin_info(
            &skel_name,
            &skel,
            &[(object.as_str(), &self.objects[di].mesh)],
        );
        if let Some(d) = info.detail.as_mut() {
            d.fallback_used = out.report.fallback_used;
            if let Some(od) = d.objects.first_mut() {
                od.matched = Some(st.shells.iter().map(|s| s.matched).sum());
                od.inpainted = Some(st.shells.iter().map(|s| s.inpainted).sum());
            }
        }
        res.warnings.extend(out.report.warnings.iter().cloned());
        res.warnings.extend(unweighted_warning(&info));
        res.skin = Some(info);
        Ok(res)
    }
}
