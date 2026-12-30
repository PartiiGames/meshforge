//! `pose`: joint rotations stored on a skinned object, so an agent can bend
//! a rig and look at it. Non-destructive: the object's mesh (the bind pose,
//! which edits act on) and its skin weights are unchanged; preview, `query`
//! (`bbox`, `volume`, `area`, `closed`) and [`Session::display_mesh`] show
//! the posed mesh, made by linear blend skinning of the evaluated modifier
//! stack. `export_glb` writes the bind mesh and skin, and with `pose_clip`
//! the pose as a one-key animation.
//!
//! Rotations are Euler angles `[rx, ry, rz]` applied about X, then Y, then
//! Z, in the joint's own bind frame (for `create_skeleton` joints, whose
//! binds have no rotation: the world axes), about the joint, on top of its
//! bind; children follow. Trigonometry is `libm`'s, so native and wasm32
//! pose to the same bits.

use super::types::*;
use super::{bbox_info, object_bboxes, strip_normals, Saved, Session, SessionObject};
use crate::anim::Trs;
use crate::math::Mat4;
use crate::skin::{euler_xyz_degrees, skin_positions};
use crate::{Mesh, Skeleton};
use std::collections::BTreeMap;
use crate::scene_graph::Affine;
use std::sync::Arc;

/// Most joint names an unknown-joint error lists.
const MAX_LISTED_JOINTS: usize = 64;

/// The pose stored on an object: joint name -> Euler degrees (`pose`),
/// joint transforms and an object transform (`sample_action`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ObjectPose {
    /// Posed joints: `[rx, ry, rz]` degrees (X, then Y, then Z, in the
    /// joint's bind frame).
    pub rotations: BTreeMap<String, [f32; 3]>,
    /// Keyed joints: translation, rotation and scale in the joint's bind
    /// frame on top of its bind (an action sampled by `sample_action`).
    /// A joint in both maps gets this transform, then the Euler rotation.
    pub joints: BTreeMap<String, Trs>,
    /// The object's transform on top of its mesh (and its skinning).
    pub transform: Option<Trs>,
    /// Rig constraints (`constraint_add`), run on the joints as the rest of
    /// the pose leaves them.
    pub constraints: Vec<super::JointConstraint>,
    /// The frame `transform` acts in: the scene's, until the object is moved
    /// as a whole (see [`NamedChannel::frame`](super::anim_cmd)).
    pub(crate) frame: Affine,
}

impl ObjectPose {
    /// Per bone of `skel`: its local pose, or `None` (bind). Names `skel`
    /// does not have are ignored.
    pub fn local_rotations(&self, skel: &Skeleton) -> Vec<Option<Mat4>> {
        let mut out: Vec<Option<Mat4>> = vec![None; skel.len()];
        for (name, t) in &self.joints {
            if let Some(j) = skel.find(name) {
                out[j as usize] = Some(t.to_mat4());
            }
        }
        for (name, r) in &self.rotations {
            if let Some(j) = skel.find(name) {
                let e = euler_xyz_degrees(*r);
                out[j as usize] = Some(match out[j as usize] {
                    Some(m) => crate::math::mat4_mul(&m, &e),
                    None => e,
                });
            }
        }
        out
    }

    /// What `transform` does in the scene.
    pub(super) fn object_matrix(&self) -> Mat4 {
        self.transform
            .map_or(crate::math::MAT4_IDENTITY, |t| in_frame(&t, &self.frame))
    }

    /// Whether the pose poses joints.
    pub fn has_joints(&self) -> bool {
        !self.rotations.is_empty() || !self.joints.is_empty() || !self.constraints.is_empty()
    }

    /// Nothing posed at all.
    pub fn is_empty(&self) -> bool {
        !self.has_joints() && self.transform.is_none()
    }
}

impl SessionObject {
    /// The object's pose (`None`: bind pose).
    pub fn pose(&self) -> Option<&ObjectPose> {
        self.pose.as_ref()
    }
}

/// `t` acting in `frame`: `F T F⁻¹`.
pub(super) fn in_frame(t: &Trs, frame: &Affine) -> Mat4 {
    if frame.is_identity() {
        return t.to_mat4();
    }
    let back = frame.inverse().unwrap_or_default();
    frame.mul(&Affine::from_trs(t)).mul(&back).to_mat4()
}

/// Largest distance between matching live vertices of `a` and `b` (same
/// slots).
fn max_offset(a: &Mesh, b: &Mesh) -> f32 {
    let (pa, pb) = (a.positions(), b.positions());
    a.vertices()
        .map(|v| {
            let (p, q) = (pa[v.index()], pb[v.index()]);
            let d = [q[0] - p[0], q[1] - p[1], q[2] - p[2]];
            (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
        })
        .fold(0.0, f32::max)
}

impl Session {
    /// The mesh preview shows for object `name`: its modifier stack
    /// evaluated and, when it has a pose (`pose`), skinned into that pose.
    /// `None` if there is no such object, or it is a set of instances with
    /// more faces together than the session's `max_total_faces`
    /// ([`Session::check_copies`]).
    pub fn display_mesh(&self, name: &str) -> Option<Arc<Mesh>> {
        let o = self.object(name)?;
        if o.shared().is_none() {
            return Some(self.display_of(o));
        }
        Some(Arc::new(match self.posed_of(o) {
            Some(m) => m,
            None => o.world_mesh("preview", self.max_total_faces()).ok()?.into_owned(),
        }))
    }

    pub(super) fn display_of(&self, o: &SessionObject) -> Arc<Mesh> {
        match self.posed_of(o) {
            Some(m) => Arc::new(m),
            None => o.evaluated(),
        }
    }

    /// The mesh `o` shows: its shape keys blended (before the modifier
    /// stack), the stack evaluated, skinned into its pose and moved by its
    /// pose transform. `None` when that is just the evaluated mesh (no
    /// active shape keys, no pose), or when the pose poses joints the
    /// object cannot show (not skinned) and nothing else changes it.
    pub(super) fn posed_of(&self, o: &SessionObject) -> Option<Mesh> {
        let keyed = crate::shape_keys::is_active(&o.mesh, &o.shape_keys);
        let pose = o.pose.as_ref();
        if pose.is_none_or(|p| p.is_empty()) && !keyed {
            return None;
        }
        let mut m = if keyed {
            let mut b = o.mesh.clone();
            let pos = crate::shape_keys::blend(&o.mesh, &o.shape_keys);
            b.positions_mut().copy_from_slice(&pos);
            if o.modifiers.is_empty() {
                b
            } else {
                (*o.modifiers.evaluate(&b).mesh).clone()
            }
        } else if o.shared().is_some() {
            o.world_mesh("preview", self.max_total_faces()).ok()?.into_owned()
        } else {
            (*o.evaluated()).clone()
        };
        if let Some(pose) = pose {
            if pose.has_joints() {
                let skel = o.skeleton.as_deref().and_then(|s| self.skeleton(s));
                match skel.filter(|_| m.skin_weights().is_some()) {
                    Some(skel) => {
                        let skin = self.pose_skin(pose, skel);
                        let mut pos = m.positions().to_vec();
                        skin_positions(&mut pos, m.skin_weights().expect("checked"), &skin);
                        m.positions_mut().copy_from_slice(&pos);
                    }
                    None if !keyed && pose.transform.is_none() => return None,
                    None => {}
                }
            }
            if pose.transform.is_some() {
                let x = pose.object_matrix();
                for p in m.positions_mut() {
                    *p = crate::math::mat4_transform_point(&x, *p);
                }
            }
        }
        strip_normals(&mut m);
        Some(m)
    }

    /// Whether `o`'s pose poses joints it can show (skeleton present,
    /// evaluated mesh skinned).
    fn joints_shown(&self, o: &SessionObject) -> bool {
        o.skeleton.as_deref().and_then(|s| self.skeleton(s)).is_some()
            && o.evaluated().skin_weights().is_some()
    }

    /// `o`'s pose with its posed and bind boxes (`None` without a pose).
    pub(super) fn pose_info(&self, o: &SessionObject) -> Option<PoseInfo> {
        let pose = o.pose.as_ref()?;
        let posed = self.posed_of(o)?;
        let bind = o.evaluated();
        let closed = posed.boundary_loops().is_empty();
        Some(PoseInfo {
            skeleton: o.skeleton.clone().unwrap_or_default(),
            rotations: pose.rotations.clone(),
            keyed_joints: Vec::new(),
            bbox: posed.bounding_box().map(bbox_info),
            bind_bbox: object_bboxes(o).0,
            max_offset: max_offset(&bind, &posed),
            volume: closed.then(|| super::volume_area(&posed).0),
            closed,
            objects: Vec::new(),
        })
    }

    /// A warning when `o` has a pose that cannot show: its evaluated mesh
    /// lost the skin weights (a modifier dropped them) or its skeleton is
    /// gone.
    pub(super) fn pose_unshown_warning(&self, o: &SessionObject) -> Option<String> {
        if !o.pose.as_ref()?.has_joints() || self.joints_shown(o) {
            return None;
        }
        Some(format!(
            "'{}' has a pose but its evaluated mesh carries no skin weights (a modifier dropped them), so the pose does not show; apply or remove that modifier, or weight the object again",
            o.name
        ))
    }

    /// Error for an object that cannot be posed.
    fn not_skinned(name: &str) -> CommandError {
        CommandError::invalid_with(
            "object",
            format!("'{name}' is not skinned, so it has nothing to pose"),
            "a skinned object (auto_weights, transfer_weights, or an imported rigged .glb)",
            format!(
                "weight it first: {{\"op\":\"auto_weights\",\"objects\":[\"{name}\"],\"joints\":[{{\"name\":\"hip\",\"head\":[0,1,0]}}]}}, then pose it"
            ),
        )
    }

    /// The objects a `pose` acts on: `object`, or every skinned object
    /// bound to `skeleton`.
    pub(super) fn pose_targets(
        &self,
        object: Option<String>,
        skeleton: Option<String>,
    ) -> Result<Vec<usize>, CommandError> {
        match (object, skeleton) {
            (Some(_), Some(_)) => Err(CommandError::invalid_with(
                "skeleton",
                "give object or skeleton, not both",
                "one of object, skeleton",
                "object poses one object; skeleton poses every object bound to it",
            )),
            (None, None) => Err(CommandError::invalid_with(
                "object",
                "names no object",
                "object, or skeleton",
                "e.g. \"object\":\"creature\", or \"skeleton\":\"rig\" to pose a body and its clothes together",
            )),
            (Some(o), None) => Ok(vec![self.require(&o)?]),
            (None, Some(sk)) => {
                if self.skeleton(&sk).is_none() {
                    return Err(CommandError::invalid_with(
                        "skeleton",
                        format!("no skeleton named '{sk}'; skeletons: {}", self.skeleton_list().join(", ")),
                        "a skeleton in the session",
                        "{\"op\":\"query\"} lists skeletons",
                    ));
                }
                let idx: Vec<usize> = (0..self.objects.len())
                    .filter(|&i| {
                        let o = &self.objects[i];
                        o.skeleton.as_deref() == Some(sk.as_str()) && o.mesh.skin_weights().is_some()
                    })
                    .collect();
                if idx.is_empty() {
                    return Err(CommandError::invalid_with(
                        "skeleton",
                        format!("no object is bound to skeleton '{sk}'"),
                        "a skeleton with skinned objects",
                        format!("weight objects to it first: {{\"op\":\"auto_weights\",\"objects\":[\"MESH\"],\"skeleton\":\"{sk}\"}}"),
                    ));
                }
                Ok(idx)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn pose(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: Option<String>,
        skeleton: Option<String>,
        rotations: Option<BTreeMap<String, [f32; 3]>>,
        degrees: bool,
        merge: bool,
        reset: bool,
    ) -> Result<CommandResult, CommandError> {
        let by_skeleton = skeleton.is_some();
        let targets = self.pose_targets(object, skeleton)?;
        let rotations = rotations.unwrap_or_default();
        let first = self.objects[targets[0]].name.clone();
        if reset && (!rotations.is_empty() || merge) {
            return Err(CommandError::invalid_with(
                "reset",
                "reset:true takes no rotations or merge",
                "reset alone, or rotations without reset",
                format!("send {{\"op\":\"pose\",\"object\":\"{first}\",\"reset\":true}} alone, then pose again"),
            ));
        }
        if !reset && rotations.is_empty() {
            return Err(CommandError::invalid_with(
                "rotations",
                "names no joint",
                "{\"joint\":[rx,ry,rz], ...}",
                "e.g. \"rotations\":{\"knee\":[60,0,0]} (degrees about X, then Y, then Z); to go back to the bind pose send \"reset\":true",
            ));
        }
        // Check everything before changing anything.
        let mut plans: Vec<(usize, String, Option<ObjectPose>)> = Vec::new();
        for &i in &targets {
            let o = &self.objects[i];
            let skinned = o.mesh.skin_weights().is_some();
            let skel_name = match (&o.skeleton, skinned) {
                (Some(s), true) => s.clone(),
                _ if reset => String::new(),
                _ => return Err(Self::not_skinned(&o.name)),
            };
            // Constraints stay (constraint_remove takes them off).
            let mut new = ObjectPose {
                constraints: o
                    .pose
                    .as_ref()
                    .map_or(Vec::new(), |p| p.constraints.clone()),
                ..Default::default()
            };
            if !reset {
                let Some(skel) = self.skeleton(&skel_name) else {
                    return Err(CommandError::Internal {
                        reason: format!(
                            "'{}' is bound to a missing skeleton '{skel_name}'",
                            o.name
                        ),
                    });
                };
                for (name, r) in &rotations {
                    if skel.find(name).is_none() {
                        return Err(unknown_joint(name, &skel_name, skel));
                    }
                    if !r.iter().all(|x| x.is_finite()) {
                        return Err(CommandError::invalid(
                            "rotations",
                            format!("'{name}' has a non-finite angle"),
                        ));
                    }
                }
                if merge {
                    new = o.pose.clone().unwrap_or_default();
                } else {
                    // New rotations replace the joints; an object transform
                    // (sample_action) stays.
                    if let Some(p) = &o.pose {
                        (new.transform, new.frame) = (p.transform, p.frame);
                    }
                }
                for (name, r) in &rotations {
                    let deg = if degrees {
                        *r
                    } else {
                        r.map(|x| x.to_degrees())
                    };
                    new.rotations.insert(name.clone(), deg);
                }
            }
            plans.push((i, skel_name, (!new.is_empty()).then_some(new)));
        }
        let mut res = CommandResult {
            op: op.into(),
            ..Default::default()
        };
        if !by_skeleton {
            res.object = Some(first.clone());
        }
        if reset && plans.iter().any(|p| p.2.is_some()) {
            res.warnings.push(
                "pose: the rotations are gone, but the object's constraints still move its joints; constraint_remove takes them off".into(),
            );
        }
        for (i, _, new) in &plans {
            if new.is_some() {
                res.warnings
                    .extend(self.idle_joint_warning(*i, new.as_ref()));
            }
            let name = self.objects[*i].name.clone();
            tx.push(Saved::Pose {
                name: name.clone(),
                pose: self.objects[*i].pose.clone(),
            });
            self.obj_mut(*i).pose = new.clone();
            res.warnings
                .extend(self.pose_unshown_warning(&self.objects[*i]));
            res.changed_objects.push(name);
        }
        let (i0, skel_name, _) = &plans[0];
        let o = &self.objects[*i0];
        if !skel_name.is_empty() {
            let mut info = self.pose_info(o).unwrap_or_else(|| {
                let b = object_bboxes(o).0;
                let ev = o.evaluated();
                let closed = ev.boundary_loops().is_empty();
                PoseInfo {
                    skeleton: skel_name.clone(),
                    bbox: b,
                    bind_bbox: b,
                    volume: closed.then(|| super::volume_area(&ev).0),
                    closed,
                    ..Default::default()
                }
            });
            if by_skeleton {
                info.objects = res.changed_objects.clone();
            }
            res.pose = Some(info);
            let others: Vec<&str> = self
                .objects
                .iter()
                .filter(|x| !res.changed_objects.contains(&x.name))
                .filter(|x| x.skeleton.as_deref() == Some(skel_name.as_str()))
                .filter(|x| x.pose != o.pose)
                .map(|x| x.name.as_str())
                .collect();
            if !others.is_empty() {
                res.warnings.push(format!(
                    "{} {} bound to skeleton '{skel_name}' too but not in this pose; pose {} as well (or pose by \"skeleton\":\"{skel_name}\") so the parts move together",
                    others.join(", "),
                    if others.len() == 1 { "is" } else { "are" },
                    if others.len() == 1 { "it" } else { "them" },
                ));
            }
        }
        Ok(res)
    }

    /// A warning for posed joints that move no vertex of object `i` (no
    /// weight on them or below them).
    fn idle_joint_warning(&self, i: usize, pose: Option<&ObjectPose>) -> Option<String> {
        let o = &self.objects[i];
        let pose = pose?;
        let skel = self.skeleton(o.skeleton.as_deref()?)?;
        let w = o.mesh.skin_weights()?;
        let mut moves = vec![false; skel.len()];
        for v in o.mesh.vertices() {
            for x in w.get(v.index()) {
                if x.weight > 0.0 {
                    if let Some(m) = moves.get_mut(x.bone as usize) {
                        *m = true;
                    }
                }
            }
        }
        // Parents come first: fold each joint into its parent, last first.
        for j in (0..skel.len()).rev() {
            if let Some(p) = skel.bones[j].parent {
                if moves[j] {
                    moves[p as usize] = true;
                }
            }
        }
        let idle: Vec<&str> = pose
            .rotations
            .iter()
            .filter(|(_, r)| **r != [0.0; 3])
            .filter(|(n, _)| skel.find(n).is_some_and(|j| !moves[j as usize]))
            .map(|(n, _)| n.as_str())
            .collect();
        (!idle.is_empty()).then(|| {
            format!(
                "joint(s) {} move no vertex of '{}' (no weight on them or their children): tips and helper joints take no weight; rotate their parent instead",
                idle.join(", "),
                o.name
            )
        })
    }

    /// `export_glb`'s `pose_clip`: per scene skeleton (`skel_map`: session
    /// name -> scene index) the pose of the first exported object bound to
    /// it that has one.
    pub(super) fn pose_clip(
        &self,
        idxs: &[usize],
        skel_map: &[(String, usize)],
        warnings: &mut Vec<String>,
    ) -> Result<crate::io::gltf::PoseClip, CommandError> {
        let mut rotations = vec![Vec::new(); skel_map.len()];
        let mut from: Vec<Option<&SessionObject>> = vec![None; skel_map.len()];
        for &i in idxs {
            let o = &self.objects[i];
            let (Some(pose), Some(sn)) = (&o.pose, &o.skeleton) else {
                continue;
            };
            let Some(&(_, k)) = skel_map.iter().find(|(n, _)| n == sn) else {
                continue;
            };
            match from[k] {
                None => {
                    let Some(skel) = self.skeleton(sn) else {
                        continue;
                    };
                    rotations[k] = self.pose_locals(pose, skel);
                    from[k] = Some(o);
                }
                Some(first) if first.pose.as_ref() != Some(pose) => warnings.push(format!(
                    "'{}' and '{}' share skeleton '{sn}' but have different poses; the clip uses '{}''s",
                    first.name, o.name, first.name
                )),
                Some(_) => {}
            }
        }
        if from.iter().all(Option::is_none) {
            return Err(CommandError::invalid_with(
                "pose_clip",
                "no exported object has a pose",
                "a posed, skinned object among the exported ones",
                "pose one first: {\"op\":\"pose\",\"object\":\"NAME\",\"rotations\":{\"JOINT\":[0,0,30]}}, or drop pose_clip",
            ));
        }
        Ok(crate::io::gltf::PoseClip {
            name: "pose".into(),
            rotations,
        })
    }
}

fn unknown_joint(name: &str, skel_name: &str, skel: &Skeleton) -> CommandError {
    unknown_joint_in("rotations", name, skel_name, skel)
}

/// An unknown-joint error on `field`, with the nearest names and the list.
pub(super) fn unknown_joint_in(
    field: &str,
    name: &str,
    skel_name: &str,
    skel: &Skeleton,
) -> CommandError {
    let names: Vec<&str> = skel.bones.iter().map(|b| b.name.as_str()).collect();
    let near = super::hints::nearest(name, names.iter().copied(), 3);
    let mut hint = String::new();
    if !near.is_empty() {
        hint.push_str(&format!("did you mean '{}'? ", near.join("' or '")));
    }
    let listed = &names[..names.len().min(MAX_LISTED_JOINTS)];
    hint.push_str(&format!("joints are: {}", listed.join(", ")));
    if names.len() > listed.len() {
        hint.push_str(&format!(" ... ({} more)", names.len() - listed.len()));
    }
    CommandError::invalid_with(
        field,
        format!("'{name}' is not a joint of skeleton '{skel_name}'"),
        "joint names of the object's skeleton",
        hint,
    )
}
