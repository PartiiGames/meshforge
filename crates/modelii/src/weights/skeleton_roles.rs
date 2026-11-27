//! Joint roles and bone geometry for `auto_weights` (design §4.1, §10).
//!
//! [`role_from_name`] is the built-in Mixamo/hlab name table. [`Rig`] turns a
//! skeleton plus roles into what the heat solve and the passes need: one
//! segment per weighted joint (joint → primary child), in-chain twist groups,
//! finger chains, hair chains, the tongue chain, eyes, `Head` and `Jaw`.

use super::api::JointRole;
use crate::math::{dot, length, sub, Point3};
use crate::skin::Skeleton;

/// The part of a joint name after any namespace (`mixamorig:LeftArm` → `LeftArm`).
pub fn base_name(name: &str) -> &str {
    name.rsplit([':', '|']).next().unwrap_or(name)
}

const FINGERS: [&str; 5] = ["thumb", "index", "middle", "ring", "pinky"];

/// True for joints that only mark a tip (`HeadTop_End`, `LeftToe_End`,
/// Mixamo's `LeftHandIndex4`). They never get weight but end their parent's
/// segment.
pub fn is_tip_name(name: &str) -> bool {
    let b = base_name(name).to_ascii_lowercase();
    if b.ends_with("_end") || b.ends_with("end") && b.len() > 3 && !b.ends_with("bend") {
        return true;
    }
    b.contains("hand") && FINGERS.iter().any(|f| b.contains(f)) && b.ends_with('4')
}

/// Role of a joint from its name: the Mixamo/hlab table of design §1 and §10.
///
/// - `NonDeform`: `Root`, `ik_*`, `socket_*`, anything with `weapon`, tip
///   markers ([`is_tip_name`]).
/// - `Hair`: `hair_*`. `Eye`: `LeftEye`/`RightEye` (and `eye_l`-style names).
///   `Tongue`: `tongue*`. `Twist`: names containing `twist`.
/// - `Finger`: `thumb`/`index`/`middle`/`ring`/`pinky` joints.
/// - Everything else: `Deform` (includes `Jaw`).
pub fn role_from_name(name: &str) -> JointRole {
    let b = base_name(name).to_ascii_lowercase();
    if b == "root"
        || b.starts_with("ik_")
        || b.starts_with("socket_")
        || b.contains("weapon")
        || is_tip_name(name)
    {
        return JointRole::NonDeform;
    }
    if b.starts_with("hair_") {
        return JointRole::Hair;
    }
    if b.starts_with("tongue") {
        return JointRole::Tongue;
    }
    let eye_like = b.ends_with("eye") || b.starts_with("eye_") || b.starts_with("eye.");
    if eye_like && !b.contains("lid") && !b.contains("brow") && !b.contains("lash") {
        return JointRole::Eye;
    }
    if b.contains("twist") {
        return JointRole::Twist;
    }
    if FINGERS.iter().any(|f| b.contains(f)) {
        return JointRole::Finger;
    }
    JointRole::Deform
}

/// Roles of every joint of `skel` from the name table.
pub fn default_roles(skel: &Skeleton) -> Vec<JointRole> {
    skel.bones.iter().map(|b| role_from_name(&b.name)).collect()
}

/// A weighted bone: joint `joint` owns the segment `a → b`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoneSeg {
    /// Joint index in the skeleton.
    pub joint: u16,
    /// Segment start (the joint position).
    pub a: Point3,
    /// Segment end (primary child, the far end of a twist group, or a leaf
    /// extension).
    pub b: Point3,
}

impl BoneSeg {
    /// Closest point parameter `t ∈ [0, 1]` and squared distance from `p`.
    #[inline]
    pub fn closest(&self, p: Point3) -> (f32, f32) {
        seg_closest(self.a, self.b, p)
    }

    /// Segment length.
    pub fn len(&self) -> f32 {
        length(sub(self.b, self.a))
    }

    /// True if the segment has zero length.
    pub fn is_empty(&self) -> bool {
        self.len() == 0.0
    }
}

/// Closest point parameter and squared distance from `p` to segment `a → b`.
#[inline]
pub fn seg_closest(a: Point3, b: Point3, p: Point3) -> (f32, f32) {
    let d = sub(b, a);
    let w = sub(p, a);
    let dd = dot(d, d);
    let t = if dd > 0.0 {
        (dot(w, d) / dd).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let e = [w[0] - t * d[0], w[1] - t * d[1], w[2] - t * d[2]];
    (t, dot(e, e))
}

/// An in-chain twist group `owner → twists… → end` (design §4.3).
#[derive(Clone, Debug, PartialEq)]
pub struct TwistGroup {
    /// The joint whose heat weight is split (`LeftForeArm`).
    pub owner: u16,
    /// The twist joints in chain order (`LeftForeArmTwist`).
    pub twists: Vec<u16>,
    /// Owner position.
    pub a: Point3,
    /// Position of the first non-twist joint after the twists (`LeftHand`).
    pub b: Point3,
}

/// A joint chain with a polyline: fingers, hair, tongue.
#[derive(Clone, Debug, PartialEq)]
pub struct Chain {
    /// The joint the chain hangs from (`LeftHand`, `Head`, `Jaw`), if any.
    pub base: Option<u16>,
    /// Chain joints in order.
    pub joints: Vec<u16>,
    /// `joints.len() + 1` points: each joint's position, then the tip (a tip
    /// joint, or a leaf extension).
    pub points: Vec<Point3>,
}

impl Chain {
    /// Length of segment `i` (joint `i` to point `i + 1`).
    pub fn seg_len(&self, i: usize) -> f32 {
        length(sub(self.points[i + 1], self.points[i]))
    }

    /// Projects `p` onto the polyline: `(segment, t in [0,1], squared distance)`.
    pub fn project(&self, p: Point3) -> (usize, f32, f32) {
        let mut best = (0, 0.0, f32::INFINITY);
        for i in 0..self.joints.len() {
            let (t, d2) = seg_closest(self.points[i], self.points[i + 1], p);
            if d2 < best.2 {
                best = (i, t, d2);
            }
        }
        best
    }
}

/// Everything the weights passes need to know about a skeleton.
#[derive(Clone, Debug, Default)]
pub struct Rig {
    /// Joint positions (translation of the bind matrix).
    pub pos: Vec<Point3>,
    /// Role of each joint.
    pub roles: Vec<JointRole>,
    /// Bones in the body heat solve (roles `Deform` and `Finger`), by joint order.
    pub bones: Vec<BoneSeg>,
    /// Twist groups.
    pub twists: Vec<TwistGroup>,
    /// Finger chains (one per finger), with `base` = the hand.
    pub fingers: Vec<Chain>,
    /// Hair chains, with `base` = the parent of the first hair joint.
    pub hair: Vec<Chain>,
    /// Tongue chain(s), with `base` = their parent (normally `Jaw`).
    pub tongues: Vec<Chain>,
    /// Eye joints.
    pub eyes: Vec<u16>,
    /// The `Head` joint.
    pub head: Option<u16>,
    /// The `Jaw` joint.
    pub jaw: Option<u16>,
}

impl Rig {
    /// Builds the rig. `roles` must have one entry per joint.
    pub fn new(skel: &Skeleton, roles: &[JointRole]) -> Rig {
        let n = skel.bones.len();
        let pos: Vec<Point3> = skel
            .bones
            .iter()
            .map(|b| [b.bind[12], b.bind[13], b.bind[14]])
            .collect();
        let mut children: Vec<Vec<u16>> = vec![Vec::new(); n];
        for (i, b) in skel.bones.iter().enumerate() {
            if let Some(p) = b.parent {
                if (p as usize) < n {
                    children[p as usize].push(i as u16);
                }
            }
        }
        let name = |j: usize| base_name(&skel.bones[j].name).to_ascii_lowercase();
        let tip_ok = |j: usize| roles[j] == JointRole::NonDeform && is_tip_name(&skel.bones[j].name);
        let parent = |j: usize| skel.bones[j].parent.map(|p| p as usize).filter(|&p| p < n);

        // Primary child: the child that continues the chain.
        let primary = |j: usize, allowed: &dyn Fn(usize) -> bool| -> Option<usize> {
            let cands: Vec<usize> = children[j]
                .iter()
                .map(|&c| c as usize)
                .filter(|&c| allowed(c))
                .collect();
            if cands.is_empty() {
                return None;
            }
            let nj = name(j);
            let prefer: Option<&str> = if nj.ends_with("hand") {
                Some("middle1")
            } else if nj == "hips" {
                Some("spine")
            } else if nj == "head" {
                Some("headtop")
            } else if nj.starts_with("spine") {
                // Top of the spine continues into the neck when there is no
                // further spine joint.
                if cands.iter().any(|&c| name(c).contains("spine")) {
                    Some("spine")
                } else {
                    Some("neck")
                }
            } else {
                None
            };
            if let Some(pf) = prefer {
                if let Some(&c) = cands.iter().find(|&&c| name(c).contains(pf)) {
                    return Some(c);
                }
            }
            if cands.len() == 1 {
                return Some(cands[0]);
            }
            // Best aligned with parent → j, nearest on ties; or nearest.
            let dir = parent(j).map(|p| sub(pos[j], pos[p]));
            let score = |c: usize| -> f32 {
                let d = sub(pos[c], pos[j]);
                let l = length(d);
                match dir {
                    Some(u) if length(u) > 0.0 && l > 0.0 => dot(d, u) / (l * length(u)),
                    _ => -l,
                }
            };
            cands
                .iter()
                .copied()
                .max_by(|&a, &b| score(a).total_cmp(&score(b)).then(b.cmp(&a)))
        };
        let leaf_ext = |j: usize| -> Point3 {
            match parent(j) {
                Some(p) => {
                    let d = sub(pos[j], pos[p]);
                    [pos[j][0] + 0.5 * d[0], pos[j][1] + 0.5 * d[1], pos[j][2] + 0.5 * d[2]]
                }
                None => pos[j],
            }
        };

        let mut rig = Rig {
            pos: pos.clone(),
            roles: roles.to_vec(),
            ..Default::default()
        };
        for j in 0..n {
            let nj = name(j);
            if nj == "head" {
                rig.head = Some(j as u16);
            }
            if nj == "jaw" {
                rig.jaw = Some(j as u16);
            }
            if roles[j] == JointRole::Eye {
                rig.eyes.push(j as u16);
            }
        }
        let body_child = |c: usize| {
            matches!(
                roles[c],
                JointRole::Deform | JointRole::Finger | JointRole::Twist
            ) || tip_ok(c)
        };
        for j in 0..n {
            if !matches!(roles[j], JointRole::Deform | JointRole::Finger) {
                continue;
            }
            let allowed = |c: usize| {
                body_child(c) && (roles[j] != JointRole::Finger || roles[c] != JointRole::Deform)
            };
            let b = match primary(j, &allowed) {
                Some(c) if roles[c] == JointRole::Twist => {
                    // Follow the twist joints to the far end of the group.
                    let mut twists = Vec::new();
                    let mut cur = c;
                    let end = loop {
                        twists.push(cur as u16);
                        let next = primary(cur, &|x| body_child(x));
                        match next {
                            Some(x) if roles[x] == JointRole::Twist && twists.len() < 16 => {
                                cur = x
                            }
                            Some(x) => break pos[x],
                            None => break leaf_ext(cur),
                        }
                    };
                    rig.twists.push(TwistGroup {
                        owner: j as u16,
                        twists,
                        a: pos[j],
                        b: end,
                    });
                    end
                }
                Some(c) => pos[c],
                None => leaf_ext(j),
            };
            rig.bones.push(BoneSeg {
                joint: j as u16,
                a: pos[j],
                b,
            });
        }

        // Chains: a run of joints of one role, starting where the parent's
        // role differs.
        let chain_of = |start: usize, role: JointRole| -> Chain {
            let mut joints = vec![start as u16];
            let mut cur = start;
            let tip = loop {
                let next = primary(cur, &|c| roles[c] == role || tip_ok(c));
                match next {
                    Some(c) if roles[c] == role && joints.len() < 64 => {
                        joints.push(c as u16);
                        cur = c;
                    }
                    Some(c) => break pos[c],
                    None => break leaf_ext(cur),
                }
            };
            let mut points: Vec<Point3> = joints.iter().map(|&j| pos[j as usize]).collect();
            points.push(tip);
            Chain {
                base: parent(start).map(|p| p as u16),
                joints,
                points,
            }
        };
        for j in 0..n {
            let r = roles[j];
            if !matches!(r, JointRole::Finger | JointRole::Hair | JointRole::Tongue) {
                continue;
            }
            if parent(j).is_some_and(|p| roles[p] == r) {
                continue;
            }
            let c = chain_of(j, r);
            match r {
                JointRole::Finger => rig.fingers.push(c),
                JointRole::Hair => rig.hair.push(c),
                _ => rig.tongues.push(c),
            }
        }
        rig
    }

    /// Bones whose segments meet `bone`'s segment, plus `bone` itself:
    /// nothing else here, the caller filters.
    pub fn bone_index_of_joint(&self, joint: u16) -> Option<usize> {
        self.bones.iter().position(|b| b.joint == joint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::MAT4_IDENTITY;

    fn at(p: Point3) -> crate::Mat4 {
        let mut m = MAT4_IDENTITY;
        m[12] = p[0];
        m[13] = p[1];
        m[14] = p[2];
        m
    }

    #[test]
    fn name_table() {
        use JointRole::*;
        let cases = [
            ("Root", NonDeform),
            ("mixamorig:Hips", Deform),
            ("mixamorig:LeftForeArmTwist", Twist),
            ("mixamorig:LeftHandIndex2", Finger),
            ("mixamorig:LeftHandIndex4", NonDeform),
            ("mixamorig:HeadTop_End", NonDeform),
            ("mixamorig:LeftToe_End", NonDeform),
            ("mixamorig:LeftToeBase", Deform),
            ("hair_3_1", Hair),
            ("LeftEye", Eye),
            ("tongue02", Tongue),
            ("Jaw", Deform),
            ("ik_hand_l", NonDeform),
            ("socket_back", NonDeform),
            ("hand_l_weapon", NonDeform),
            ("hl_spine02", Deform),
            ("mixamorig:LeftUpLeg", Deform),
        ];
        for (n, r) in cases {
            assert_eq!(role_from_name(n), r, "{n}");
        }
    }

    #[test]
    fn twist_group_and_segments() {
        let mut s = Skeleton::with_root("Root");
        let arm = s.add_bone("mixamorig:LeftArm", Some(0), at([0.0, 0.0, 0.0])).unwrap();
        let tw = s.add_bone("mixamorig:LeftArmTwist", Some(arm), at([1.0, 0.0, 0.0])).unwrap();
        let fa = s.add_bone("mixamorig:LeftForeArm", Some(tw), at([2.0, 0.0, 0.0])).unwrap();
        let _sock = s.add_bone("socket_l", Some(fa), at([2.0, 5.0, 0.0])).unwrap();
        let roles = default_roles(&s);
        let rig = Rig::new(&s, &roles);
        assert_eq!(rig.bones.len(), 2);
        assert_eq!(rig.bones[0].b, [2.0, 0.0, 0.0]);
        // Leaf: extended by half the parent distance (from the twist joint).
        assert_eq!(rig.bones[1].b, [2.5, 0.0, 0.0]);
        assert_eq!(rig.twists.len(), 1);
        assert_eq!(rig.twists[0].twists, vec![tw]);
    }
}
