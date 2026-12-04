//! Rig overlays for `meshforge preview`: `--skeleton` (joints as dots,
//! bones as lines, drawn over the mesh in the object's pose) and
//! `--weights JOINT` (faces coloured by that joint's skin weight, blue 0 to
//! red 1). Both only add to what an [`Item`](super::Item) carries, so they
//! work with every render style.

use super::raster::{Canvas, Rgb, Sv};
use crate::error::{CliError, CliResult};
use meshforge::command::{Session, SessionObject};
use meshforge::{Mesh, Skeleton};

/// Bone lines (x-ray: drawn over the mesh).
const BONE: [u8; 3] = [70, 215, 255];
/// Joint dots.
const JOINT: [u8; 3] = [255, 236, 120];
/// Dark edge under lines and dots, so they read on any surface.
const UNDER: [u8; 3] = [10, 12, 16];

/// A skeleton to draw: bones as `[parent, child]` segments and joints, in
/// world space.
#[derive(Clone, Debug, Default)]
pub(super) struct Overlay {
    pub bones: Vec<[[f32; 3]; 2]>,
    pub joints: Vec<[f32; 3]>,
}

impl Overlay {
    fn add(&mut self, skel: &Skeleton, local: &[Option<meshforge::Mat4>]) {
        let world = skel.pose_world(local);
        let at = |m: &meshforge::Mat4| [m[12], m[13], m[14]];
        for (j, b) in skel.bones.iter().enumerate() {
            self.joints.push(at(&world[j]));
            if let Some(p) = b.parent {
                self.bones.push([at(&world[p as usize]), at(&world[j])]);
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.joints.is_empty()
    }
}

/// The skeleton of object `o` in its pose (empty if it is not skinned).
pub(super) fn object_overlay(session: &Session, o: &SessionObject) -> Overlay {
    let mut ov = Overlay::default();
    if let Some(skel) = o.skeleton.as_deref().and_then(|n| session.skeleton(n)) {
        let local = o
            .pose()
            .map(|p| p.local_rotations(skel))
            .unwrap_or_default();
        ov.add(skel, &local);
    }
    ov
}

/// Every skeleton of the session that no drawn object is bound to, in bind
/// pose (e.g. right after `create_skeleton`, to check the joints sit inside
/// the mesh before `auto_weights`).
pub(super) fn unbound_overlay(session: &Session, drawn: &[&SessionObject]) -> Overlay {
    let mut ov = Overlay::default();
    for name in session.skeleton_list() {
        if drawn.iter().any(|o| o.skeleton.as_deref() == Some(name)) {
            continue;
        }
        if let Some(s) = session.skeleton(name) {
            ov.add(s, &[]);
        }
    }
    ov
}

/// Blue (0) -> cyan -> green -> yellow -> red (1), display space.
fn ramp(w: f32) -> Rgb {
    const STOPS: [Rgb; 5] = [
        [0.10, 0.18, 0.85],
        [0.10, 0.75, 0.90],
        [0.20, 0.80, 0.25],
        [0.95, 0.85, 0.15],
        [0.90, 0.15, 0.10],
    ];
    let t = w.clamp(0.0, 1.0) * 4.0;
    let k = (t.floor() as usize).min(3);
    let f = t - k as f32;
    let (a, b) = (STOPS[k], STOPS[k + 1]);
    [
        a[0] + (b[0] - a[0]) * f,
        a[1] + (b[1] - a[1]) * f,
        a[2] + (b[2] - a[2]) * f,
    ]
}

/// The joint names of the session's skeletons, for errors.
fn joint_list(session: &Session) -> String {
    let mut names: Vec<&str> = Vec::new();
    for s in session.skeleton_list() {
        if let Some(sk) = session.skeleton(s) {
            names.extend(sk.bones.iter().map(|b| b.name.as_str()));
        }
    }
    let n = names.len();
    names.truncate(64);
    let more = if n > names.len() {
        format!(" ... ({} more)", n - names.len())
    } else {
        String::new()
    };
    format!("joints: {}{more}", names.join(", "))
}

/// Checks that `joint` names a joint of some drawn object's skeleton.
pub(super) fn check_weights_joint(
    session: &Session,
    drawn: &[&SessionObject],
    joint: &str,
) -> CliResult<()> {
    let skinned: Vec<&&SessionObject> = drawn
        .iter()
        .filter(|o| o.skeleton.is_some() && o.mesh.skin_weights().is_some())
        .collect();
    if skinned.is_empty() {
        return Err(CliError::usage("--weights: no drawn object is skinned")
            .hint("weight it first, e.g. --commands '{\"op\":\"auto_weights\",\"objects\":[\"NAME\"],\"joints\":[...]}', or pick a skinned object with --object"));
    }
    let found = skinned.iter().any(|o| {
        o.skeleton
            .as_deref()
            .and_then(|n| session.skeleton(n))
            .is_some_and(|s| s.find(joint).is_some())
    });
    if found {
        Ok(())
    } else {
        Err(
            CliError::usage(format!("--weights: no joint named '{joint}'"))
                .hint(joint_list(session)),
        )
    }
}

/// Per triangle (`tris` index `m`'s vertex slots): the ramp colour of the
/// mean weight of `joint` on its corners. `None` when `o` is not skinned
/// to a skeleton with that joint (the triangle keeps its own colour).
pub(super) fn weight_colors(
    session: &Session,
    o: &SessionObject,
    m: &Mesh,
    tris: &[[u32; 3]],
    joint: &str,
) -> Option<Vec<Option<Rgb>>> {
    let skel = session.skeleton(o.skeleton.as_deref()?)?;
    let j = skel.find(joint)?;
    let w = m.skin_weights()?;
    let of = |v: u32| -> f32 {
        if (v as usize) >= w.len() {
            return 0.0;
        }
        let inf = w.get(v as usize);
        let total: f32 = inf.iter().map(|i| i.weight).sum();
        let mine: f32 = inf.iter().filter(|i| i.bone == j).map(|i| i.weight).sum();
        if total > 0.0 {
            mine / total
        } else {
            0.0
        }
    };
    Some(
        tris.iter()
            .map(|t| Some(ramp((of(t[0]) + of(t[1]) + of(t[2])) / 3.0)))
            .collect(),
    )
}

/// Draws `ov` over the tile (no depth test: the bones show through the
/// mesh), with `project` mapping world points to the tile.
pub(super) fn draw(cv: &mut Canvas, ov: &Overlay, size: usize, project: &dyn Fn([f32; 3]) -> Sv) {
    let thick = |cv: &mut Canvas, a: Sv, b: Sv, col: [u8; 3], w: i32| {
        for dx in -w..=w {
            for dy in -w..=w {
                let o = |p: Sv| Sv {
                    x: p.x + dx as f32,
                    y: p.y + dy as f32,
                    ..p
                };
                cv.line(o(a), o(b), f32::INFINITY, col);
            }
        }
    };
    let w = if size >= 384 { 1 } else { 0 };
    for [a, b] in &ov.bones {
        thick(cv, project(*a), project(*b), UNDER, w + 1);
    }
    for [a, b] in &ov.bones {
        thick(cv, project(*a), project(*b), BONE, w);
    }
    let r = (size / 128).max(2) as i64;
    for p in &ov.joints {
        let s = project(*p);
        cv.dot(s, r + 1, f32::INFINITY, UNDER);
        cv.dot(s, r, f32::INFINITY, JOINT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ramp_ends() {
        let near = |a: Rgb, b: Rgb| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-6);
        assert!(near(ramp(0.0), [0.10, 0.18, 0.85]));
        assert!(near(ramp(1.0), [0.90, 0.15, 0.10]));
        assert!(ramp(0.5)[1] > 0.7);
    }
}
