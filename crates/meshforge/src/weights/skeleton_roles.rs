//! Joint roles and bone geometry for `auto_weights` (design §4.1, §10).
//!
//! [`role_from_name`] is the built-in joint name table (Mixamo and humanoid/VRM names). [`Rig`] turns a
//! skeleton plus roles into what the heat solve and the passes need: one
//! segment per weighted joint (joint → primary child), in-chain twist groups,
//! finger chains, hair chains, the tongue chain, eyes, `Head` and `Jaw`.

use super::api::JointRole;
use crate::math::{add, cross, dot, length, normalize, scale, sub, Point3, Vec3};
use crate::skin::Skeleton;

/// The part of a joint name after any namespace (`mixamorig:LeftArm` → `LeftArm`).
pub fn base_name(name: &str) -> &str {
    name.rsplit([':', '|']).next().unwrap_or(name)
}

/// Finger names: Mixamo's (`LeftHandPinky1`) and the humanoid / VRM style
/// (`LeftLittleProximal`).
const FINGERS: [&str; 6] = ["thumb", "index", "middle", "ring", "pinky", "little"];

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

/// Role of a joint from its name: the Mixamo and humanoid table of design §1 and §10.
///
/// - `NonDeform`: `Root`, `ik_*`, `socket_*`, anything with `weapon`, tip
///   markers ([`is_tip_name`]).
/// - `Hair`: `hair_*`. `Eye`: `LeftEye`/`RightEye` (and `eye_l`-style names).
///   `Tongue`: `tongue*`. `Twist`: names containing `twist`.
/// - `Finger`: `thumb`/`index`/`middle`/`ring`/`pinky` (or `little`) joints.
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

/// An arm's shoulder joints, found from the hand up: the clavicle is the
/// first ancestor of the hand whose parent branches (three or more
/// children: the upper spine with the neck and both clavicles).
#[derive(Clone, Debug, PartialEq)]
pub struct Shoulder {
    /// The clavicle (`LeftShoulder`).
    pub clavicle: u16,
    /// Its parent, the upper spine (`Spine2`).
    pub spine: u16,
    /// The spine's child towards the head (`Neck`), if any.
    pub neck: Option<u16>,
    /// The upper arm (`LeftArm`).
    pub arm: u16,
    /// The elbow (`LeftForeArm`).
    pub elbow: u16,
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
    /// Per finger chain: the unit direction from the finger axis towards
    /// the palm (the side the finger curls to), perpendicular to the
    /// finger, when the rig shows it (see [`finger_palm_dirs`]). `None` for
    /// thumbs and when it cannot be told.
    pub finger_palm: Vec<Option<Vec3>>,
    /// Per finger chain: true for a thumb (its first bone is the metacarpal).
    pub finger_thumb: Vec<bool>,
    /// One per arm that the rig shows (see [`Shoulder`]).
    pub shoulders: Vec<Shoulder>,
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
        let tip_ok =
            |j: usize| roles[j] == JointRole::NonDeform && is_tip_name(&skel.bones[j].name);
        let parent = |j: usize| skel.bones[j].parent.map(|p| p as usize).filter(|&p| p < n);

        // Primary child: the child that continues the chain.
        let primary = |j: usize, allowed: &dyn Fn(usize) -> bool| -> Option<usize> {
            let nj = name(j);
            // The jaw branches off the head; it never continues it (a head
            // bone ending at the jaw leaves the cranium without a bone).
            let cands: Vec<usize> = children[j]
                .iter()
                .map(|&c| c as usize)
                .filter(|&c| allowed(c) && !(nj == "head" && name(c) == "jaw"))
                .collect();
            if cands.is_empty() {
                return None;
            }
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
        // A leaf continues its parent's direction for half the parent's
        // length; the head (no `HeadTop`) for twice the neck's, since the
        // cranium is far longer than the neck bone. [`Rig::fit_leaf_bones`]
        // refits both to the mesh when one is known.
        let leaf_ext = |j: usize| -> Point3 {
            match parent(j) {
                Some(p) => {
                    let d = sub(pos[j], pos[p]);
                    let f = if name(j) == "head" { 2.0 } else { 0.5 };
                    [
                        pos[j][0] + f * d[0],
                        pos[j][1] + f * d[1],
                        pos[j][2] + f * d[2],
                    ]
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
                            Some(x) if roles[x] == JointRole::Twist && twists.len() < 16 => cur = x,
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
        let thumb: Vec<bool> = rig
            .fingers
            .iter()
            .map(|c| name(c.joints[0] as usize).contains("thumb"))
            .collect();
        rig.finger_palm = finger_palm_dirs(&rig.fingers, &thumb);
        rig.finger_thumb = thumb;
        // Shoulders, from each hand up (deforming joints only; twist
        // joints skipped).
        let mut hands: Vec<usize> = rig
            .fingers
            .iter()
            .filter_map(|c| c.base.map(|b| b as usize))
            .collect();
        hands.sort_unstable();
        hands.dedup();
        for h in hands {
            let mut path = vec![h];
            let mut j = h;
            while let Some(p) = parent(j) {
                if children[p].len() >= 3 || path.len() > 10 {
                    break;
                }
                path.push(p);
                j = p;
            }
            let core: Vec<usize> = path
                .iter()
                .copied()
                .filter(|&q| roles[q] == JointRole::Deform)
                .collect();
            let Some(spine) = parent(j) else { continue };
            if core.len() < 4 || children[spine].len() < 3 || roles[spine] != JointRole::Deform {
                continue;
            }
            let k = core.len();
            let neck = rig.head.and_then(|hd| {
                children[spine].iter().map(|&c| c as usize).find(|&c| {
                    let mut x = Some(hd as usize);
                    while let Some(y) = x {
                        if y == c {
                            return true;
                        }
                        x = parent(y);
                    }
                    false
                })
            });
            rig.shoulders.push(Shoulder {
                clavicle: core[k - 1] as u16,
                spine: spine as u16,
                neck: neck.map(|n| n as u16),
                arm: core[k - 2] as u16,
                elbow: core[k - 3] as u16,
            });
        }
        rig
    }

    /// Refits every leaf bone (one whose segment ends at no joint: a leaf
    /// extension) to the surface in `bvh`: the segment keeps its direction
    /// and ends at `frac` of the distance from the joint to the first surface
    /// hit along it. Leaf extensions are guesses (on many rigs the toes, thumbs, head
    /// and jaw have no tip joint): too long, they leave the body (a toe bone
    /// through the toe tip makes the toe vertices see no bone); too short,
    /// they leave a region far from every bone (the cranium). Bones whose
    /// joint is not enclosed (the ray escapes) keep their segment.
    pub fn fit_leaf_bones(&mut self, bvh: &super::bvh::Bvh, frac: f32) {
        let pos = &self.pos;
        for b in &mut self.bones {
            if pos.contains(&b.b) {
                continue;
            }
            let l = b.len();
            if l <= 0.0 {
                continue;
            }
            let u = scale(sub(b.b, b.a), 1.0 / l);
            let reach = 20.0 * l;
            // Must be inside: the ray back along -u hits the surface too.
            let fwd = bvh.intersect_closest(b.a, scale(u, reach), 0.0, 1.0);
            let back = bvh.intersect_any(b.a, scale(u, -reach), 0.0, 1.0);
            if let (Some(h), true) = (fwd, back) {
                let s = h.t * reach;
                if s > 0.0 {
                    b.b = add(b.a, scale(u, frac * s));
                }
            }
        }
    }

    /// Bones whose segments meet `bone`'s segment, plus `bone` itself:
    /// nothing else here, the caller filters.
    pub fn bone_index_of_joint(&self, joint: u16) -> Option<usize> {
        self.bones.iter().position(|b| b.joint == joint)
    }
}

/// Palm side of each finger chain (`thumb[i]` marks thumbs, which get
/// `None`). Per hand (chains sharing a `base`):
/// 1. With a thumb and at least two other fingers: the normal of the plane
///    through the finger direction and the line across the first knuckles,
///    on the side of the thumb tip. A relaxed or rest-pose thumb opposes
///    the palm; if its tip is within 10% of its distance from that plane,
///    this step gives no answer.
/// 2. Else the rest-pose curl of the finger itself (fingers rest slightly
///    curled towards the palm), if it bends by more than about 3°.
/// 3. Else `None`.
pub fn finger_palm_dirs(fingers: &[Chain], thumb: &[bool]) -> Vec<Option<Vec3>> {
    let dir = |c: &Chain| {
        let d = sub(c.points[c.points.len() - 1], c.points[0]);
        (length(d) > 0.0).then(|| normalize(d))
    };
    let perp = |v: Vec3, d: Vec3| -> Option<Vec3> {
        let q = sub(v, scale(d, dot(v, d)));
        (length(q) > 1e-6).then(|| normalize(q))
    };
    let mut out = vec![None; fingers.len()];
    for (i, c) in fingers.iter().enumerate() {
        if thumb[i] {
            continue;
        }
        let Some(d) = dir(c) else { continue };
        // 1. Thumb side of the knuckle plane.
        let hand: Vec<usize> = (0..fingers.len())
            .filter(|&k| fingers[k].base == c.base && c.base.is_some())
            .collect();
        let others: Vec<usize> = hand.iter().copied().filter(|&k| !thumb[k]).collect();
        let th = hand.iter().copied().find(|&k| thumb[k]);
        let mut palm = None;
        if let (Some(th), true) = (th, others.len() >= 2) {
            // The two first knuckles farthest apart.
            let mut best = (0f32, others[0], others[1]);
            for &a in &others {
                for &b in &others {
                    let l = length(sub(fingers[a].points[0], fingers[b].points[0]));
                    if l > best.0 {
                        best = (l, a, b);
                    }
                }
            }
            let across = sub(fingers[best.1].points[0], fingers[best.2].points[0]);
            let n = cross(across, d);
            if length(n) > 1e-9 {
                let n = normalize(n);
                let mut mid = [0f32; 3];
                for &k in &others {
                    mid = crate::math::add(
                        mid,
                        scale(fingers[k].points[0], 1.0 / others.len() as f32),
                    );
                }
                let tip = fingers[th].points[fingers[th].points.len() - 1];
                let off = sub(tip, mid);
                let side = dot(off, n);
                if side.abs() > 0.1 * length(off) {
                    palm = perp(if side > 0.0 { n } else { scale(n, -1.0) }, d);
                }
            }
        }
        // 2. Rest-pose curl.
        if palm.is_none() && c.points.len() >= 3 {
            let mut curl = [0f32; 3];
            let mut bend = 0f32;
            for k in 1..c.points.len() - 1 {
                let (a, b) = (
                    sub(c.points[k], c.points[k - 1]),
                    sub(c.points[k + 1], c.points[k]),
                );
                if length(a) > 0.0 && length(b) > 0.0 {
                    let (a, b) = (normalize(a), normalize(b));
                    curl = crate::math::add(curl, sub(b, a));
                    bend += libm::asinf(length(cross(a, b)));
                }
            }
            if bend > 3f32.to_radians() {
                palm = perp(curl, d);
            }
        }
        out[i] = palm;
    }
    out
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
    fn finger_palm_from_thumb_and_curl() {
        // Fingers along +X, thumb tip on +Y: the palm is +Y.
        let mut s = Skeleton::with_root("Root");
        let hand = s
            .add_bone("LeftHand", Some(0), at([0.0, 0.0, 0.0]))
            .unwrap();
        for (f, z) in [("Index", 0.5), ("Middle", 0.0), ("Pinky", -0.5)] {
            let mut p = hand;
            for k in 1..4 {
                p = s
                    .add_bone(&format!("LeftHand{f}{k}"), Some(p), at([k as f32, 0.0, z]))
                    .unwrap();
            }
        }
        let mut p = hand;
        for (k, q) in [[0.5, 0.5, 1.0], [1.0, 1.0, 1.0]].iter().enumerate() {
            p = s
                .add_bone(&format!("LeftHandThumb{}", k + 1), Some(p), at(*q))
                .unwrap();
        }
        let rig = Rig::new(&s, &default_roles(&s));
        assert_eq!(rig.fingers.len(), 4);
        for (c, palm) in rig.fingers.iter().zip(&rig.finger_palm) {
            if s.bones[c.joints[0] as usize].name.contains("Thumb") {
                assert!(palm.is_none());
            } else {
                let n = palm.expect("palm side found");
                assert!(n[1] > 0.99, "{n:?}");
            }
        }
        // One finger, no thumb: its rest curl (towards -Z) decides, and a
        // straight one gives no answer.
        for (bend, want) in [(0.2f32, Some(-1.0f32)), (0.0, None)] {
            let mut s = Skeleton::with_root("Root");
            let hand = s
                .add_bone("LeftHand", Some(0), at([0.0, 0.0, 0.0]))
                .unwrap();
            let mut p = hand;
            for k in 1..4 {
                let z = -bend * (k as f32 - 1.0).powi(2);
                p = s
                    .add_bone(
                        &format!("LeftHandIndex{k}"),
                        Some(p),
                        at([k as f32, 0.0, z]),
                    )
                    .unwrap();
            }
            let rig = Rig::new(&s, &default_roles(&s));
            let got = rig.finger_palm[0].map(|n| n[2].signum());
            assert_eq!(got, want, "bend {bend}");
        }
    }

    #[test]
    fn twist_group_and_segments() {
        let mut s = Skeleton::with_root("Root");
        let arm = s
            .add_bone("mixamorig:LeftArm", Some(0), at([0.0, 0.0, 0.0]))
            .unwrap();
        let tw = s
            .add_bone("mixamorig:LeftArmTwist", Some(arm), at([1.0, 0.0, 0.0]))
            .unwrap();
        let fa = s
            .add_bone("mixamorig:LeftForeArm", Some(tw), at([2.0, 0.0, 0.0]))
            .unwrap();
        let _sock = s
            .add_bone("socket_l", Some(fa), at([2.0, 5.0, 0.0]))
            .unwrap();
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
