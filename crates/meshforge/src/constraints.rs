//! Rig constraints: rules that move a skeleton's joints after its pose
//! (keys, sampled actions) is set: copy, limit and tracking constraints,
//! `child_of`, and inverse kinematics.
//!
//! [`ConstrainedRig::new`] checks the constraints and works out one fixed
//! order; [`ConstrainedRig::evaluate`] poses the joints. The math runs in
//! `f64` with `libm`, one joint at a time, so native and wasm32 give the
//! same bits.
//!
//! # Order
//!
//! A joint is posed from its parent and its local pose, then its
//! constraints run in the order they are listed, each on the result of the
//! one before. A constraint reads its target joint after all of the
//! target's own constraints (and after any IK that moves the target). An
//! IK constraint on a joint (the tip) turns the `chain_length` joints above
//! it: it runs once those joints, their constraints and its target are
//! done; the tip's constraints listed after the IK run on the solved pose.
//! Joints that do not depend on each other go by index. A loop (a joint
//! that needs itself, directly or through targets and chains) is refused
//! ([`ConstraintError::Cycle`]), and so are two IK chains that turn the
//! same joint ([`ConstraintError::SharedChain`]).
//!
//! # Spaces
//!
//! `Pose` is the skeleton's own space, `World` that space moved by the
//! object's transform, `Local` a joint relative to its rest pose under its
//! posed parent (all zero in bind pose). An external target (a point, an
//! object) has no parent: its local space is world space.
//!
//! Influence blends each constraint's result with the pose before it:
//! translation and scale linearly, rotation along the short arc (IK: the
//! turn of each chain joint relative to its parent).

mod ik;
mod xform;

use crate::anim::Trs;
use crate::math::Mat4;
use crate::skin::Skeleton;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::fmt;
use xform::*;

/// The space a constraint reads or writes a transform in (see the module
/// docs).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Space {
    /// The pose moved by the object's transform.
    #[default]
    World,
    /// The skeleton's own space.
    Pose,
    /// Relative to the joint's rest pose under its posed parent.
    Local,
}

/// What a constraint points at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// A joint of the same skeleton.
    Joint(usize),
    /// Entry of the world matrices given to [`ConstrainedRig::evaluate`]
    /// (a point, an object).
    External(usize),
}

/// A signed axis of a joint (`axis` 0..3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SignedAxis {
    /// 0, 1, 2: x, y, z.
    pub axis: usize,
    /// The negative direction.
    pub negative: bool,
}

/// How a copied rotation joins the joint's own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RotationMix {
    /// Instead of it.
    #[default]
    Replace,
    /// Euler angles added.
    Add,
    /// Turned by the copy after its own rotation, as if the copy were a
    /// parent's (`copy · own`).
    Before,
    /// Turned by the copy in its own frame, as if a child's (`own · copy`).
    After,
}

/// How a copied transform joins the joint's own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TransformMix {
    /// Instead of it.
    #[default]
    Replace,
    /// `copy · own`.
    Before,
    /// `own · copy`.
    After,
}

/// `[min, max]` per axis; `None` leaves the axis alone.
pub type AxisRanges = [Option<[f32; 2]>; 3];

/// What a constraint does.
#[derive(Clone, Debug, PartialEq)]
pub enum ConstraintKind {
    /// Moves the joint to the target's position.
    CopyLocation {
        /// Source.
        target: Target,
        /// Axes copied.
        axes: [bool; 3],
        /// Axes negated.
        invert: [bool; 3],
        /// Add to the joint's own position.
        offset: bool,
        /// Space the joint is written in.
        space: Space,
        /// Space the target is read in.
        target_space: Space,
    },
    /// Turns the joint like the target.
    CopyRotation {
        /// Source.
        target: Target,
        /// Axes copied (Euler angles, X then Y then Z).
        axes: [bool; 3],
        /// Axes negated.
        invert: [bool; 3],
        /// How it joins the joint's own rotation.
        mix: RotationMix,
        /// Space the joint is written in.
        space: Space,
        /// Space the target is read in.
        target_space: Space,
    },
    /// Scales the joint like the target.
    CopyScale {
        /// Source.
        target: Target,
        /// Axes copied.
        axes: [bool; 3],
        /// The target's scale is raised to this.
        power: f32,
        /// Use one factor, the cube root of the three multiplied.
        uniform: bool,
        /// Multiply the joint's own scale.
        offset: bool,
        /// Space the joint is written in.
        space: Space,
        /// Space the target is read in.
        target_space: Space,
    },
    /// Copies position, rotation and scale.
    CopyTransforms {
        /// Source.
        target: Target,
        /// How it joins the joint's own transform.
        mix: TransformMix,
        /// Space the joint is written in.
        space: Space,
        /// Space the target is read in.
        target_space: Space,
    },
    /// Keeps the position inside a box.
    LimitLocation {
        /// Range per axis.
        limits: AxisRanges,
        /// Space the limits are in.
        space: Space,
    },
    /// Keeps the Euler angles (X, then Y, then Z) inside ranges.
    LimitRotation {
        /// Degrees per axis.
        limits: AxisRanges,
        /// Space the limits are in.
        space: Space,
    },
    /// Keeps the scale inside ranges.
    LimitScale {
        /// Range per axis.
        limits: AxisRanges,
        /// Space the limits are in.
        space: Space,
    },
    /// Points an axis at the target by the smallest turn.
    DampedTrack {
        /// What to point at.
        target: Target,
        /// The joint's axis that points.
        axis: SignedAxis,
    },
    /// Points an axis at the target and keeps another one upright.
    TrackTo {
        /// What to point at.
        target: Target,
        /// The joint's axis that points.
        axis: SignedAxis,
        /// The joint's axis kept upright (if it is `axis`, the next one).
        up_axis: usize,
        /// World direction of up.
        up: [f32; 3],
    },
    /// Points an axis at the target and scales along it to reach it.
    StretchTo {
        /// What to reach.
        target: Target,
        /// The joint's axis that stretches.
        axis: SignedAxis,
        /// Distance at which the scale is 1 (> 0), before the object's
        /// transform scales it.
        rest_length: f32,
        /// How strongly the other axes thin: 1 keeps the volume, 0 keeps
        /// their scale.
        bulge: f32,
    },
    /// Follows the target like a child: `target · inverse · joint`, in
    /// world space (a joint target: in the skeleton's own space, so moving
    /// the whole object does not count twice).
    ChildOf {
        /// The parent.
        target: Target,
        /// Usually the inverse of the target's matrix (in that space) when
        /// the constraint was made, so nothing jumps.
        inverse: Mat4,
        /// Follow its position.
        location: bool,
        /// Follow its rotation.
        rotation: bool,
        /// Follow its scale.
        scale: bool,
    },
    /// Inverse kinematics: turns the joints above so this joint reaches
    /// the target.
    Ik {
        /// Where the joint goes.
        target: Target,
        /// How many joints above turn (0: all, up to the root).
        chain_length: usize,
        /// The second joint of the chain points to this side.
        pole: Option<Target>,
        /// Extra turn about the line from the chain's root to its tip,
        /// degrees.
        pole_angle: f32,
        /// Most solver steps (chains solved in closed form take none).
        iterations: u32,
        /// Distance accepted; default 1e-5 of the chain's length.
        tolerance: Option<f32>,
        /// Joints of the chain with limits: Euler degrees (X, then Y, then
        /// Z) relative to rest, `None` free, equal ends locked.
        limits: Vec<(usize, AxisRanges)>,
        /// Largest stretch of the chain when the target is out of reach
        /// (1: none). The joints move apart; nothing is scaled.
        max_stretch: f32,
    },
}

impl ConstraintKind {
    fn targets(&self) -> [Option<Target>; 2] {
        use ConstraintKind::*;
        match self {
            CopyLocation { target, .. }
            | CopyRotation { target, .. }
            | CopyScale { target, .. }
            | CopyTransforms { target, .. }
            | DampedTrack { target, .. }
            | TrackTo { target, .. }
            | StretchTo { target, .. }
            | ChildOf { target, .. } => [Some(*target), None],
            Ik { target, pole, .. } => [Some(*target), *pole],
            LimitLocation { .. } | LimitRotation { .. } | LimitScale { .. } => [None, None],
        }
    }
}

/// A constraint on one joint.
#[derive(Clone, Debug, PartialEq)]
pub struct RigConstraint {
    /// The joint it moves (IK: the tip).
    pub joint: usize,
    /// 0 (no effect) to 1.
    pub influence: f32,
    /// Left out (of the order and the loop check too).
    pub mute: bool,
    /// What it does.
    pub kind: ConstraintKind,
}

/// Constraints that cannot be evaluated. `constraint` counts in the list
/// given to [`ConstrainedRig::new`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConstraintError {
    /// A joint index the skeleton does not have.
    NoJoint {
        /// Constraint.
        constraint: usize,
        /// The index.
        joint: usize,
    },
    /// An IK chain longer than the joints above its tip.
    ChainTooLong {
        /// Constraint.
        constraint: usize,
        /// Joints above the tip.
        available: usize,
    },
    /// IK limits on a joint the chain does not turn.
    LimitOutsideChain {
        /// Constraint.
        constraint: usize,
        /// The joint.
        joint: usize,
    },
    /// Two IK constraints turn the same joint.
    SharedChain {
        /// First constraint.
        first: usize,
        /// Second constraint.
        second: usize,
        /// A joint both turn.
        joint: usize,
    },
    /// Joints that need each other, in order round the loop.
    Cycle {
        /// Joint indices (each needs the next, the last the first).
        joints: Vec<usize>,
    },
}

impl fmt::Display for ConstraintError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConstraintError::NoJoint { constraint, joint } => {
                write!(f, "constraint {constraint}: no joint {joint}")
            }
            ConstraintError::ChainTooLong {
                constraint,
                available,
            } => write!(
                f,
                "constraint {constraint}: only {available} joints above the tip"
            ),
            ConstraintError::LimitOutsideChain { constraint, joint } => write!(
                f,
                "constraint {constraint}: limits on joint {joint}, which its chain does not turn"
            ),
            ConstraintError::SharedChain {
                first,
                second,
                joint,
            } => write!(
                f,
                "constraints {first} and {second} both turn joint {joint}"
            ),
            ConstraintError::Cycle { joints } => {
                write!(f, "joints {joints:?} depend on each other")
            }
        }
    }
}
impl std::error::Error for ConstraintError {}

/// How an IK constraint ended.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IkReport {
    /// Constraint index.
    pub constraint: usize,
    /// World distance from the tip to the target (after influence and
    /// before the tip's later constraints); `f32::MAX` if it is not finite.
    pub distance: f32,
    /// Solver steps.
    pub iterations: u32,
    /// The chain was straight before it was solved and has no pole and no
    /// limits: nothing in the rig says to which side it bends.
    pub free_side: bool,
}

/// The pose [`ConstrainedRig::evaluate`] found.
#[derive(Clone, Debug)]
pub struct ConstrainedPose {
    state: Vec<Xf>,
    /// One entry per active IK constraint, in evaluation order.
    pub ik: Vec<IkReport>,
}

impl ConstrainedPose {
    /// Pose-space matrix per joint, like [`Skeleton::pose_world`].
    pub fn matrices(&self) -> Vec<Mat4> {
        self.state.iter().map(|x| x.to_mat4()).collect()
    }

    /// Pose-space position of joint `j`.
    pub fn position(&self, j: usize) -> [f32; 3] {
        self.state[j].t.map(|x| x as f32)
    }
}

/// One step of the evaluation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// Pose a joint from its parent, then run the constraints before its
    /// IK (all of them when it has none).
    Pose(usize),
    /// Solve the IK of this tip.
    Ik(usize),
    /// Run the constraints after its IK.
    After(usize),
}

/// A skeleton with its constraints, checked and ordered.
#[derive(Clone, Debug)]
pub struct ConstrainedRig {
    parent: Vec<Option<usize>>,
    local_bind: Vec<Xf>,
    constraints: Vec<RigConstraint>,
    /// Active constraints per joint, in list order.
    on: Vec<Vec<usize>>,
    /// Per IK tip: the position of its IK in `on`.
    ik_at: Vec<Option<usize>>,
    /// Per IK tip: the joints it turns, topmost first.
    chain: Vec<Vec<usize>>,
    steps: Vec<Step>,
}

/// `l` times `scale`. A range given the wrong way round holds its upper end,
/// one that is not finite is none: neither may panic in a `clamp`.
fn ranges(l: &AxisRanges, scale: f64) -> ik::AxisLimits {
    l.map(|r| {
        r.filter(|r| r.iter().all(|x| x.is_finite()))
            .map(|[a, b]| (a.min(b) as f64 * scale, b as f64 * scale))
    })
}

/// Largest matrix entry or coordinate a posed joint may have. Far beyond any
/// scene, and far enough below `f32::MAX` for the skinning that follows.
const MAX_ENTRY: f64 = 1e12;

fn in_range(x: &Xf) -> bool {
    let ok = |v: &f64| v.abs() <= MAX_ENTRY;
    x.t.iter().all(ok) && x.m.iter().flatten().all(ok)
}

fn clamp_axes(v: V3, l: &ik::AxisLimits) -> V3 {
    std::array::from_fn(|k| match l[k] {
        // Comparisons: `max` and `min` may return either zero of -0 and 0.
        Some((lo, _)) if v[k] < lo => lo,
        Some((_, hi)) if v[k] > hi => hi,
        _ => v[k],
    })
}

const DEG: f64 = std::f64::consts::PI / 180.0;

/// `x` with its columns scaled to the lengths `size`.
fn with_size(x: &Xf, size: V3) -> Xf {
    let now = x.size();
    let mut m = x.m;
    let mut r = None;
    for k in 0..3 {
        m[k] = if now[k] > 1e-30 {
            mul(m[k], size[k] / now[k])
        } else {
            mul(r.get_or_insert_with(|| rotation_of(&x.m))[k], size[k])
        };
    }
    Xf { m, t: x.t }
}

/// `x` with its rotation replaced (scale and shear stay).
fn with_rotation(x: &Xf, r: &M3) -> Xf {
    let s = m3_mul(&m3_t(&rotation_of(&x.m)), &x.m);
    Xf {
        m: m3_mul(r, &s),
        t: x.t,
    }
}

impl ConstrainedRig {
    /// Checks `constraints` against `skel` and orders them.
    pub fn new(
        skel: &Skeleton,
        constraints: Vec<RigConstraint>,
    ) -> Result<ConstrainedRig, ConstraintError> {
        let n = skel.len();
        let parent: Vec<Option<usize>> = skel
            .bones
            .iter()
            .enumerate()
            .map(|(j, b)| b.parent.map(|p| p as usize).filter(|&p| p < j))
            .collect();
        let binds: Vec<Xf> = skel.bones.iter().map(|b| Xf::from_mat4(&b.bind)).collect();
        let local_bind = (0..n)
            .map(|j| match parent[j].and_then(|p| binds[p].inverse()) {
                Some(i) => i.then(&binds[j]),
                None => binds[j],
            })
            .collect();
        let mut on: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut ik_at: Vec<Option<usize>> = vec![None; n];
        let mut chain: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut turned: Vec<Option<(usize, usize)>> = vec![None; n];
        for (ci, c) in constraints.iter().enumerate() {
            let bad = |joint: usize| ConstraintError::NoJoint {
                constraint: ci,
                joint,
            };
            if c.joint >= n {
                return Err(bad(c.joint));
            }
            for t in c.kind.targets().into_iter().flatten() {
                if let Target::Joint(j) = t {
                    if j >= n {
                        return Err(bad(j));
                    }
                }
            }
            let mut moved = Vec::new();
            if let ConstraintKind::Ik {
                chain_length,
                limits,
                ..
            } = &c.kind
            {
                let mut up = parent[c.joint];
                while let Some(j) = up {
                    if *chain_length != 0 && moved.len() == *chain_length {
                        break;
                    }
                    moved.push(j);
                    up = parent[j];
                }
                if moved.is_empty() || moved.len() < *chain_length {
                    return Err(ConstraintError::ChainTooLong {
                        constraint: ci,
                        available: moved.len(),
                    });
                }
                moved.reverse();
                if let Some((j, _)) = limits.iter().find(|(j, _)| !moved.contains(j)) {
                    return Err(ConstraintError::LimitOutsideChain {
                        constraint: ci,
                        joint: *j,
                    });
                }
            }
            if c.mute {
                continue;
            }
            if !moved.is_empty() {
                for &j in &moved {
                    if let Some((first, _)) = turned[j] {
                        return Err(ConstraintError::SharedChain {
                            first,
                            second: ci,
                            joint: j,
                        });
                    }
                    turned[j] = Some((ci, c.joint));
                }
                ik_at[c.joint] = Some(on[c.joint].len());
                chain[c.joint] = moved;
            }
            on[c.joint].push(ci);
        }

        // Steps as nodes: 3j pose, 3j+1 IK, 3j+2 after the IK.
        let exists = |x: usize| x % 3 == 0 || ik_at[x / 3].is_some();
        // A joint once its own constraints ran / once nothing moves it.
        let own = |j: usize| if ik_at[j].is_some() { 3 * j + 2 } else { 3 * j };
        let done = |j: usize| match turned[j] {
            Some((_, tip)) => 3 * tip + 1,
            None => own(j),
        };
        let mut needs: Vec<Vec<usize>> = vec![Vec::new(); 3 * n];
        for j in 0..n {
            let targets = |list: &[usize], out: &mut Vec<usize>| {
                for &ci in list {
                    for t in constraints[ci].kind.targets().into_iter().flatten() {
                        if let Target::Joint(t) = t {
                            out.push(done(t));
                        }
                    }
                }
            };
            if let Some(p) = parent[j] {
                // Inside a chain (and for its tip) the parent as it is
                // before the chain is solved.
                let inside = turned[p].is_some_and(|(_, tip)| {
                    tip == j || turned[j].is_some_and(|(_, other)| other == tip)
                });
                needs[3 * j].push(if inside { own(p) } else { done(p) });
            }
            match ik_at[j] {
                None => targets(&on[j], &mut needs[3 * j]),
                Some(at) => {
                    targets(&on[j][..at], &mut needs[3 * j]);
                    needs[3 * j + 1].push(3 * j);
                    needs[3 * j + 1].extend(chain[j].iter().map(|&m| own(m)));
                    targets(&on[j][at..=at], &mut needs[3 * j + 1]);
                    needs[3 * j + 2].push(3 * j + 1);
                    targets(&on[j][at + 1..], &mut needs[3 * j + 2]);
                }
            }
        }
        let mut open: Vec<usize> = needs.iter().map(Vec::len).collect();
        let mut feeds: Vec<Vec<usize>> = vec![Vec::new(); 3 * n];
        for (x, ns) in needs.iter().enumerate() {
            for &y in ns {
                feeds[y].push(x);
            }
        }
        let mut ready: BinaryHeap<Reverse<usize>> = (0..3 * n)
            .filter(|&x| exists(x) && open[x] == 0)
            .map(Reverse)
            .collect();
        let total = (0..3 * n).filter(|&x| exists(x)).count();
        let mut steps = Vec::with_capacity(total);
        let mut finished = vec![false; 3 * n];
        while let Some(Reverse(x)) = ready.pop() {
            finished[x] = true;
            steps.push(match x % 3 {
                0 => Step::Pose(x / 3),
                1 => Step::Ik(x / 3),
                _ => Step::After(x / 3),
            });
            for &y in &feeds[x] {
                open[y] -= 1;
                if open[y] == 0 {
                    ready.push(Reverse(y));
                }
            }
        }
        if steps.len() < total {
            // Every unfinished step needs an unfinished one: walk until a
            // step comes back.
            let mut at = (0..3 * n).find(|&x| exists(x) && !finished[x]).unwrap_or(0);
            let mut path: Vec<usize> = Vec::new();
            loop {
                if let Some(k) = path.iter().position(|&x| x == at) {
                    let mut joints: Vec<usize> = path[k..].iter().map(|x| x / 3).collect();
                    joints.dedup();
                    if joints.len() > 1 && joints.first() == joints.last() {
                        joints.pop();
                    }
                    return Err(ConstraintError::Cycle { joints });
                }
                path.push(at);
                match needs[at].iter().find(|&&y| !finished[y]) {
                    Some(&y) => at = y,
                    None => {
                        return Err(ConstraintError::Cycle {
                            joints: vec![at / 3],
                        })
                    }
                }
            }
        }
        Ok(ConstrainedRig {
            parent,
            local_bind,
            constraints,
            on,
            ik_at,
            chain,
            steps,
        })
    }

    /// Constraint indices in the order they run.
    pub fn order(&self) -> Vec<usize> {
        let mut out = Vec::new();
        for s in &self.steps {
            match *s {
                Step::Pose(j) => {
                    let end = self.ik_at[j].unwrap_or(self.on[j].len());
                    out.extend(&self.on[j][..end]);
                }
                Step::Ik(j) => out.extend(self.ik_at[j].map(|a| self.on[j][a])),
                Step::After(j) => {
                    out.extend(&self.on[j][self.ik_at[j].map_or(0, |a| a + 1)..]);
                }
            }
        }
        out
    }

    /// The joints an IK constraint turns, topmost first (empty for others
    /// and for muted ones).
    pub fn ik_chain(&self, constraint: usize) -> &[usize] {
        match self.constraints.get(constraint) {
            Some(c) if !c.mute && matches!(c.kind, ConstraintKind::Ik { .. }) => {
                &self.chain[c.joint]
            }
            _ => &[],
        }
    }

    /// Poses the joints: `local` as in [`Skeleton::pose_world`] (on top of
    /// each joint's bind), `object` the object's transform (pose space to
    /// world), `externals` the world matrices [`Target::External`] names
    /// (a missing one leaves its constraint out).
    ///
    /// The result is always finite: a constraint whose result is not, or is
    /// beyond 1e12, leaves its joint as it was, and a joint whose own pose is
    /// stays at rest under its parent.
    pub fn evaluate(
        &self,
        local: &[Option<Mat4>],
        object: &Mat4,
        externals: &[Mat4],
    ) -> ConstrainedPose {
        let object = Xf::from_mat4(object);
        let ev = Eval {
            rig: self,
            object,
            object_inv: object.inverse(),
            externals,
        };
        let mut out = ConstrainedPose {
            state: vec![Xf::ID; self.parent.len()],
            ik: Vec::new(),
        };
        for s in &self.steps {
            match *s {
                Step::Pose(j) => {
                    let rest = ev.rest(&out.state, j);
                    let mut x = rest;
                    if let Some(l) = local.get(j).and_then(Option::as_ref) {
                        x = x.then(&Xf::from_mat4(l));
                    }
                    out.state[j] = match self.parent[j] {
                        _ if in_range(&x) => x,
                        _ if in_range(&rest) => rest,
                        Some(p) => out.state[p],
                        None => Xf::ID,
                    };
                    let end = self.ik_at[j].unwrap_or(self.on[j].len());
                    for &ci in &self.on[j][..end] {
                        ev.apply(&mut out.state, ci);
                    }
                }
                Step::Ik(j) => {
                    if let Some(a) = self.ik_at[j] {
                        let r = ev.ik(&mut out.state, self.on[j][a]);
                        out.ik.extend(r);
                    }
                }
                Step::After(j) => {
                    for &ci in &self.on[j][self.ik_at[j].map_or(0, |a| a + 1)..] {
                        ev.apply(&mut out.state, ci);
                    }
                }
            }
        }
        out
    }

    /// `pose` as plain local transforms (translation, rotation, scale on
    /// top of each joint's bind), so posing with them needs no
    /// constraints. Shear cannot be stored that way (glTF has none): each
    /// joint makes up for what its parents lost, and the second value is
    /// the largest difference left in a matrix entry.
    pub fn locals(&self, pose: &ConstrainedPose) -> (Vec<Trs>, f32) {
        let mut baked: Vec<Xf> = Vec::with_capacity(pose.state.len());
        let mut out = Vec::with_capacity(pose.state.len());
        let mut lost = 0.0f64;
        for (j, want) in pose.state.iter().enumerate() {
            let rest = match self.parent[j] {
                Some(p) => baked[p].then(&self.local_bind[j]),
                None => self.local_bind[j],
            };
            // Under a joint scaled to (almost) nothing no local transform
            // brings it back.
            let l = match rest.inverse().map(|i| i.then(want)) {
                Some(l) if in_range(&l) => l,
                _ => Xf::ID,
            };
            let r = rotation_of(&l.m);
            let s = m3_mul(&m3_t(&r), &l.m);
            let size = [s[0][0], s[1][1], s[2][2]];
            let got = rest.then(&Xf {
                m: std::array::from_fn(|k| mul(r[k], size[k])),
                t: l.t,
            });
            for c in 0..3 {
                lost = lost.max((got.t[c] - want.t[c]).abs());
                for k in 0..3 {
                    lost = lost.max((got.m[c][k] - want.m[c][k]).abs());
                }
            }
            baked.push(got);
            out.push(Trs {
                translation: l.t.map(|x| x as f32),
                rotation: quat_of(&r).map(|x| x as f32),
                scale: size.map(|x| x as f32),
            });
        }
        (out, lost as f32)
    }
}

struct Eval<'a> {
    rig: &'a ConstrainedRig,
    object: Xf,
    object_inv: Option<Xf>,
    externals: &'a [Mat4],
}

impl Eval<'_> {
    /// Joint `j`'s rest pose under its parent as posed now.
    fn rest(&self, state: &[Xf], j: usize) -> Xf {
        match self.rig.parent[j] {
            Some(p) => state[p].then(&self.rig.local_bind[j]),
            None => self.rig.local_bind[j],
        }
    }

    fn world(&self, state: &[Xf], t: Target) -> Option<Xf> {
        match t {
            Target::Joint(j) => Some(self.object.then(&state[j])),
            Target::External(i) => self.externals.get(i).map(Xf::from_mat4),
        }
    }

    fn target(&self, state: &[Xf], t: Target, space: Space) -> Option<Xf> {
        match (t, space) {
            (Target::Joint(j), Space::Pose) => Some(state[j]),
            (Target::Joint(j), Space::Local) => {
                Some(self.rest(state, j).inverse()?.then(&state[j]))
            }
            (Target::External(_), Space::Pose) => {
                Some(self.object_inv?.then(&self.world(state, t)?))
            }
            _ => self.world(state, t),
        }
    }

    /// Runs constraint `ci` (not IK) on its joint. What cannot be computed
    /// (a missing target, a collapsed space) leaves the joint as it is.
    fn apply(&self, state: &mut [Xf], ci: usize) {
        let c = &self.rig.constraints[ci];
        let influence = (c.influence as f64).clamp(0.0, 1.0);
        if influence == 0.0 {
            return;
        }
        let was = state[c.joint];
        let Some(new) = self.constrained(state, c) else {
            return;
        };
        let new = if influence < 1.0 {
            was.blend(&new, influence)
        } else {
            new
        };
        if in_range(&new) {
            state[c.joint] = new;
        }
    }

    /// `f` on the joint's transform in `space`.
    fn in_space(
        &self,
        state: &[Xf],
        joint: usize,
        space: Space,
        f: impl FnOnce(Xf) -> Xf,
    ) -> Option<Xf> {
        let x = state[joint];
        Some(match space {
            Space::Pose => f(x),
            Space::World => self.object_inv?.then(&f(self.object.then(&x))),
            Space::Local => {
                let rest = self.rest(state, joint);
                rest.then(&f(rest.inverse()?.then(&x)))
            }
        })
    }

    /// The joint's pose after constraint `c` at full influence.
    fn constrained(&self, state: &[Xf], c: &RigConstraint) -> Option<Xf> {
        use ConstraintKind::*;
        let j = c.joint;
        match &c.kind {
            CopyLocation {
                target,
                axes,
                invert,
                offset,
                space,
                target_space,
            } => {
                let t = self.target(state, *target, *target_space)?.t;
                self.in_space(state, j, *space, |mut x| {
                    for k in 0..3 {
                        if axes[k] {
                            let v = if invert[k] { -t[k] } else { t[k] };
                            x.t[k] = if *offset { x.t[k] + v } else { v };
                        }
                    }
                    x
                })
            }
            CopyRotation {
                target,
                axes,
                invert,
                mix,
                space,
                target_space,
            } => {
                let r = rotation_of(&self.target(state, *target, *target_space)?.m);
                let whole = *axes == [true; 3] && *invert == [false; 3];
                self.in_space(state, j, *space, |x| {
                    let own = rotation_of(&x.m);
                    // The chosen angles; the others from `rest`.
                    let pick = |rest: V3, add: bool| {
                        let e = to_euler(&r);
                        from_euler(std::array::from_fn(|k| {
                            let v = if invert[k] { -e[k] } else { e[k] };
                            match (axes[k], add) {
                                (true, true) => rest[k] + v,
                                (true, false) => v,
                                (false, _) => rest[k],
                            }
                        }))
                    };
                    let copy = || if whole { r } else { pick([0.0; 3], false) };
                    let new = match mix {
                        RotationMix::Replace if whole => r,
                        RotationMix::Replace => pick(to_euler(&own), false),
                        RotationMix::Add => pick(to_euler(&own), true),
                        RotationMix::Before => m3_mul(&copy(), &own),
                        RotationMix::After => m3_mul(&own, &copy()),
                    };
                    with_rotation(&x, &new)
                })
            }
            CopyScale {
                target,
                axes,
                power,
                uniform,
                offset,
                space,
                target_space,
            } => {
                let mut s = self.target(state, *target, *target_space)?.size();
                if *uniform {
                    s = [libm::cbrt(s[0] * s[1] * s[2]); 3];
                }
                if *power != 1.0 {
                    s = s.map(|v| libm::pow(v, *power as f64));
                }
                self.in_space(state, j, *space, |x| {
                    let own = x.size();
                    let size = std::array::from_fn(|k| match (axes[k], offset) {
                        (true, true) => own[k] * s[k],
                        (true, false) => s[k],
                        (false, _) => own[k],
                    });
                    with_size(&x, size)
                })
            }
            CopyTransforms {
                target,
                mix,
                space,
                target_space,
            } => {
                let t = self.target(state, *target, *target_space)?;
                self.in_space(state, j, *space, |x| match mix {
                    TransformMix::Replace => t,
                    TransformMix::Before => t.then(&x),
                    TransformMix::After => x.then(&t),
                })
            }
            LimitLocation { limits, space } => {
                let l = ranges(limits, 1.0);
                self.in_space(state, j, *space, |mut x| {
                    x.t = clamp_axes(x.t, &l);
                    x
                })
            }
            LimitRotation { limits, space } => {
                let l = ranges(limits, DEG);
                self.in_space(state, j, *space, |x| {
                    let e = to_euler(&rotation_of(&x.m));
                    let new = clamp_axes(e, &l);
                    if new == e {
                        x
                    } else {
                        with_rotation(&x, &from_euler(new))
                    }
                })
            }
            LimitScale { limits, space } => {
                let l = ranges(limits, 1.0);
                self.in_space(state, j, *space, |x| {
                    let s = x.size();
                    let new = clamp_axes(s, &l);
                    if new == s {
                        x
                    } else {
                        with_size(&x, new)
                    }
                })
            }
            DampedTrack { target, axis } => {
                let to = self.world(state, *target)?.t;
                self.in_space(state, j, Space::World, |x| point_at(x, to, *axis).0)
            }
            TrackTo {
                target,
                axis,
                up_axis,
                up,
            } => {
                let to = self.world(state, *target)?.t;
                let up = unit(up.map(|v| v as f64)).unwrap_or(I3[1]);
                self.in_space(state, j, Space::World, |x| {
                    let Some(d) = unit(sub(to, x.t)) else {
                        return x;
                    };
                    let a = if axis.negative { mul(d, -1.0) } else { d };
                    // The axis that points cannot be the upright one too.
                    let k = axis.axis % 3;
                    let m = match up_axis % 3 {
                        m if m == k => (k + 1) % 3,
                        m => m,
                    };
                    // Straight up or down: keep the up axis where it is.
                    let own = rotation_of(&x.m)[m];
                    let u = perpendicular(a, if len(across(up, a)) > 1e-6 { up } else { own });
                    let third = 3 - k - m;
                    let mut r = I3;
                    r[k] = a;
                    r[m] = u;
                    // x = y × z and its rotations.
                    r[third] = cross(r[(third + 1) % 3], r[(third + 2) % 3]);
                    with_rotation(&x, &r)
                })
            }
            StretchTo {
                target,
                axis,
                rest_length,
                bulge,
            } => {
                let to = self.world(state, *target)?.t;
                // The object's own scale stretches nothing.
                let grown = libm::cbrt(m3_det(&self.object.m).abs());
                self.in_space(state, j, Space::World, |x| {
                    let (mut x, d) = point_at(x, to, *axis);
                    let s = d / (*rest_length as f64 * grown);
                    if !(s > 0.0 && s.is_finite()) {
                        return x;
                    }
                    let thin = if *bulge == 0.0 {
                        1.0
                    } else {
                        libm::pow(1.0 / s, 0.5 * *bulge as f64)
                    };
                    for k in 0..3 {
                        x.m[k] = mul(x.m[k], if k == axis.axis % 3 { s } else { thin });
                    }
                    x
                })
            }
            ChildOf {
                target,
                inverse,
                location,
                rotation,
                scale,
            } => {
                let space = match target {
                    Target::Joint(_) => Space::Pose,
                    Target::External(_) => Space::World,
                };
                let p = parts(
                    self.target(state, *target, space)?,
                    *location,
                    *rotation,
                    *scale,
                )
                .then(&Xf::from_mat4(inverse));
                self.in_space(state, j, space, |x| p.then(&x))
            }
            Ik { .. } => None,
        }
    }

    fn ik(&self, state: &mut [Xf], ci: usize) -> Option<IkReport> {
        let c = &self.rig.constraints[ci];
        let ConstraintKind::Ik {
            target,
            pole,
            pole_angle,
            iterations,
            tolerance,
            limits,
            max_stretch,
            ..
        } = &c.kind
        else {
            return None;
        };
        let moved = &self.rig.chain[c.joint];
        let goal = ik::Goal {
            target: self.target(state, *target, Space::Pose)?.t,
            pole: match pole {
                Some(p) => Some(self.target(state, *p, Space::Pose)?.t),
                None => None,
            },
            pole_angle: *pole_angle as f64 * DEG,
            max_stretch: *max_stretch as f64,
            iterations: *iterations,
            tolerance: tolerance.map(|t| t as f64),
        };
        let influence = (c.influence as f64).clamp(0.0, 1.0);
        let mut chain = ik::Chain {
            p: moved
                .iter()
                .chain([&c.joint])
                .map(|&j| state[j].t)
                .collect(),
            w: moved.iter().map(|&j| rotation_of(&state[j].m)).collect(),
            rest: Vec::with_capacity(moved.len()),
            limits: moved
                .iter()
                .map(|j| {
                    let l = limits.iter().find(|(x, _)| x == j)?;
                    // Free on every axis is no limit at all.
                    (l.1 != [None; 3]).then(|| ranges(&l.1, DEG))
                })
                .collect(),
        };
        for (i, &j) in moved.iter().enumerate() {
            let rest = rotation_of(&self.rest(state, j).m);
            chain.rest.push(if i == 0 {
                rest
            } else {
                m3_mul(&m3_t(&chain.w[i - 1]), &rest)
            });
        }
        let free_side = influence > 0.0
            && goal.pole.is_none()
            && chain.limits.iter().all(Option::is_none)
            && chain.is_straight();
        let mut sol = if influence > 0.0 {
            ik::solve(&chain, &goal)
        } else {
            ik::Solution {
                turn: vec![I3; moved.len()],
                stretch: 1.0,
                iterations: 0,
            }
        };
        if influence < 1.0 {
            // Each joint's turn relative to its parent's.
            let mut full = I3;
            let mut part = I3;
            for t in &mut sol.turn {
                let rel = m3_mul(&m3_t(&full), t);
                full = *t;
                part = m3_mul(&part, &rotation_power(&rel, influence));
                *t = part;
            }
            sol.stretch = 1.0 + (sol.stretch - 1.0) * influence;
        }
        let p = chain.positions(&sol.turn, sol.stretch);
        if p.iter().flatten().all(|x| x.abs() <= MAX_ENTRY) {
            for (i, &j) in moved.iter().chain([&c.joint]).enumerate() {
                let turn = &sol.turn[i.min(moved.len() - 1)];
                state[j] = Xf {
                    m: m3_mul(turn, &state[j].m),
                    t: p[i],
                };
            }
        }
        let tip = self.object.point(state[c.joint].t);
        let distance = len(sub(tip, self.object.point(goal.target)));
        Some(IkReport {
            constraint: ci,
            // `min` takes the number when the other one is NaN.
            distance: distance.min(f64::from(f32::MAX)) as f32,
            iterations: sol.iterations,
            free_side,
        })
    }
}

/// The chosen parts of `p`; the others as in the identity.
fn parts(p: Xf, location: bool, rotation: bool, scale: bool) -> Xf {
    if location && rotation && scale {
        return p;
    }
    let r = if rotation { rotation_of(&p.m) } else { I3 };
    let s = if scale { p.size() } else { [1.0; 3] };
    Xf {
        m: std::array::from_fn(|k| mul(r[k], s[k])),
        t: if location { p.t } else { [0.0; 3] },
    }
}

/// The parts of `target` a [`ConstraintKind::ChildOf`] with these settings
/// follows: invert it for the `inverse` that keeps the joint in place.
pub fn followed(target: &Mat4, location: bool, rotation: bool, scale: bool) -> Mat4 {
    parts(Xf::from_mat4(target), location, rotation, scale).to_mat4()
}

/// `x` turned by the smallest rotation that points `axis` at `to`, and the
/// distance to it.
fn point_at(x: Xf, to: V3, axis: SignedAxis) -> (Xf, f64) {
    let v = sub(to, x.t);
    let k = axis.axis % 3;
    let (Some(d), Some(mut a)) = (unit(v), unit(x.m[k])) else {
        return (x, len(v));
    };
    if axis.negative {
        a = mul(a, -1.0);
    }
    let r = swing(a, d, x.m[(k + 1) % 3]);
    (
        Xf {
            m: m3_mul(&r, &x.m),
            t: x.t,
        },
        len(v),
    )
}

#[cfg(test)]
#[path = "constraints/tests.rs"]
mod tests;
