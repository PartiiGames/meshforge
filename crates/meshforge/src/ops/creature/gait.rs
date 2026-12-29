//! Idle and walk: feet are placed first (a planted foot moves back at one
//! steady speed, so it does not slide when the game moves the animal at
//! that speed), then the legs are solved to reach them.

use super::layout::{Foot, Layout};
use crate::anim::{quat_conj, quat_mul, quat_normalize, quat_rotate, Action, Channel, Curve, Interpolation, Path, Target};
use crate::math::{add, sub, Vec3};

type Q = [f32; 4];
const ID: Q = [0.0, 0.0, 0.0, 1.0];
const TAU: f32 = std::f32::consts::TAU;

fn rot(axis: usize, a: f32) -> Q {
    let mut q = [0.0, 0.0, 0.0, libm::cosf(0.5 * a)];
    q[axis] = libm::sinf(0.5 * a);
    q
}

fn deg(d: f32) -> f32 {
    d.to_radians()
}

/// `sin` of a phase in turns.
fn wave(t: f32) -> f32 {
    libm::sinf(TAU * t)
}

/// One pose: local rotations, and the pelvis offset.
struct Pose {
    rot: Vec<Q>,
    pelvis: Vec3,
}

/// Where one foot is.
#[derive(Clone, Copy)]
struct Step {
    /// Toe joint, body units.
    toe: Vec3,
    /// Turn of the metapodial (wrist or ankle to toes) forward, radians.
    lean: f32,
    /// Turn of the foot, toes down, radians.
    tip: f32,
}

struct Rig<'a> {
    l: &'a Layout,
    pelvis: usize,
}

impl Rig<'_> {
    fn find(&self, role: &str) -> usize {
        self.l.joints.iter().position(|j| j.role == role).expect("joint role")
    }

    /// Global rotation and position of every joint.
    fn world(&self, p: &Pose) -> Vec<(Q, Vec3)> {
        let mut w: Vec<(Q, Vec3)> = Vec::with_capacity(self.l.joints.len());
        for (i, j) in self.l.joints.iter().enumerate() {
            w.push(match j.parent {
                None => (p.rot[i], j.pos),
                Some(k) => {
                    let (q, o) = w[k];
                    let mut d = sub(j.pos, self.l.joints[k].pos);
                    if i == self.pelvis {
                        d = add(d, p.pelvis);
                    }
                    (quat_mul(q, p.rot[i]), add(o, quat_rotate(q, d)))
                }
            });
        }
        w
    }

    /// Turns the leg `ids` (hip, knee, ankle, toes or the front ones) so its
    /// toe joint is at `s.toe`. Returns how far short it falls.
    fn reach(&self, p: &mut Pose, ids: [usize; 4], s: Step) -> f32 {
        let rest = |i: usize| self.l.joints[ids[i]].pos;
        let parent = self.l.joints[ids[0]].parent.expect("leg has a parent");
        let w = self.world(p);
        let (pq, _) = w[parent];
        let a = w[ids[0]].1;
        let c = add(s.toe, quat_rotate(rot(0, s.lean), sub(rest(2), rest(3))));
        let v0 = sub(rest(2), rest(0));
        let v = sub(c, a);
        let side = |d: Vec3| libm::atan2f(d[0], -d[1]);
        let roll = side(v) - side(v0);
        let qr = rot(2, roll);
        let v = quat_rotate(quat_conj(qr), v);
        let ang = |d: Vec3| libm::atan2f(d[2], d[1]);
        let len = |d: Vec3| (d[1] * d[1] + d[2] * d[2]).sqrt();
        let (u1, u2) = (sub(rest(1), rest(0)), sub(rest(2), rest(1)));
        let (l1, l2) = (len(u1), len(u2));
        let full = (l1 + l2) * 0.9995;
        let want = len(v);
        let d = want.clamp((l1 - l2).abs() * 1.02 + 1e-4, full);
        let inner = libm::acosf(((l1 * l1 + d * d - l2 * l2) / (2.0 * l1 * d)).clamp(-1.0, 1.0));
        // The joint keeps bending the way it bends at rest.
        let bend = if v0[1] * u1[2] - v0[2] * u1[1] >= 0.0 { 1.0 } else { -1.0 };
        let a1 = ang(v) + bend * inner;
        let da = a1 - ang(u1);
        let b = [0.0, l1 * libm::cosf(a1), l1 * libm::sinf(a1)];
        let av = ang(v);
        let e = [0.0, d * libm::cosf(av), d * libm::sinf(av)];
        let db = ang(sub(e, b)) - ang(u2);
        let ga = quat_mul(qr, rot(0, da));
        let gb = quat_mul(qr, rot(0, db));
        let gc = rot(0, s.lean);
        let gd = rot(0, s.tip);
        p.rot[ids[0]] = quat_mul(quat_conj(pq), ga);
        p.rot[ids[1]] = quat_mul(quat_conj(ga), gb);
        p.rot[ids[2]] = quat_mul(quat_conj(gb), gc);
        p.rot[ids[3]] = quat_mul(quat_conj(gc), gd);
        (want - d).abs()
    }

    fn legs(&self) -> [([usize; 4], bool, f32); 4] {
        let ids = |n: [&str; 4], s: &str| n.map(|r| self.find(&format!("{r}.{s}")));
        let hind = ["hip", "knee", "ankle", "hind_toes"];
        let fore = ["shoulder", "elbow", "wrist", "fore_toes"];
        // Lateral sequence: each hind foot is followed by the front foot of
        // the same side.
        [
            (ids(hind, "L"), false, 0.0),
            (ids(fore, "L"), true, 0.25),
            (ids(hind, "R"), false, 0.5),
            (ids(fore, "R"), true, 0.75),
        ]
    }

    fn chain(&self, name: &str) -> Vec<usize> {
        (1..)
            .map_while(|i| self.l.joints.iter().position(|j| j.role == format!("{name}.{i}")))
            .collect()
    }
}

/// Both clips and the walk's ground speed in metres per second.
pub(super) struct Clips {
    pub actions: Vec<Action>,
    pub walk_speed: f32,
    /// How far, at worst, a leg falls short of where its foot should be,
    /// body units. Under [`REACHED`] in a sound walk.
    pub short: f32,
}

/// A foot this close to its place, in body units, is there.
pub(super) const REACHED: f32 = 1e-4;

/// Share of the cycle a foot is on the ground.
const DUTY: f32 = 0.62;

pub(super) fn clips(l: &Layout) -> Clips {
    let rig = Rig { l, pelvis: 1 };
    let secs = 0.95 * (l.unit * l.withers / 0.55).sqrt().sqrt();
    let mut k = 1.0f32;
    let mut walk;
    // Shorter steps until every foot is reached.
    loop {
        let r = walk_poses(&rig, k);
        walk = r;
        if walk.1 < REACHED || k < 0.2 {
            break;
        }
        k *= 0.92;
    }
    let speed = stride(l) * k / (DUTY * secs) * l.unit;
    Clips {
        actions: vec![action(&rig, "idle", &idle_poses(&rig), 4.0), action(&rig, "walk", &walk.0, secs)],
        walk_speed: speed,
        short: walk.1,
    }
}

/// Ground covered while a foot is down, body units.
fn stride(l: &Layout) -> f32 {
    0.62 * l.elbow_y / 0.515
}

const WALK_KEYS: usize = 32;

fn walk_poses(rig: &Rig, k: f32) -> (Vec<Pose>, f32) {
    let l = rig.l;
    let legs = rig.legs();
    let (spine, neck, tail) = (rig.chain("spine"), rig.chain("neck"), rig.chain("tail"));
    let head = rig.find("head");
    let leg_len = l.elbow_y;
    let s = stride(l) * k;
    let hoof = l.foot == Foot::Hoof;
    let mut worst = 0.0f32;
    let poses = (0..WALK_KEYS)
        .map(|i| {
            let t = i as f32 / WALK_KEYS as f32;
            let mut p = Pose { rot: vec![ID; l.joints.len()], pelvis: [0.0; 3] };
            // The trunk rises over each supporting leg, twice a cycle.
            p.pelvis = [
                0.010 * wave(t + 0.08),
                -0.022 * leg_len / 0.5 + 0.008 * wave(2.0 * t + 0.10),
                0.0,
            ];
            let roll = deg(2.2) * wave(t + 0.05);
            let yaw = deg(3.0) * wave(t + 0.30);
            p.rot[rig.pelvis] = quat_mul(rot(1, yaw), rot(2, roll));
            for (n, &j) in spine.iter().enumerate() {
                let c = 1.0 / spine.len() as f32;
                let sag = deg(0.7) * wave(2.0 * t + 0.2 * n as f32);
                p.rot[j] = quat_mul(rot(1, -1.7 * yaw * c), quat_mul(rot(2, -1.6 * roll * c), rot(0, sag)));
            }
            let nod = deg(if hoof { 3.2 } else { 2.2 }) * wave(2.0 * t + 0.35);
            for &j in &neck {
                p.rot[j] = quat_mul(rot(1, 0.35 * yaw), rot(0, nod / neck.len() as f32 + deg(1.0)));
            }
            p.rot[head] = quat_mul(rot(1, 0.35 * yaw), rot(0, -0.8 * nod - deg(1.5)));
            for (n, &j) in tail.iter().enumerate() {
                let amp = deg(if hoof { 2.0 } else { 5.0 });
                p.rot[j] = quat_mul(rot(1, amp * wave(t - 0.10 * n as f32)), rot(0, deg(1.5) * wave(2.0 * t - 0.12 * n as f32)));
            }
            for (ids, front, off) in legs {
                let u = t - off;
                let u = u - u.floor();
                let rest = l.joints[ids[3]].pos;
                let st = foot(u, s, front, hoof, leg_len);
                let toe = [rest[0] * 0.88, rest[1] + st.toe[1], rest[2] + st.toe[2] + if front { 0.02 } else { 0.0 }];
                if front {
                    // The blade swings with the leg, which lengthens the step.
                    let blade = l.joints[ids[0]].parent.expect("scapula");
                    p.rot[blade] = rot(0, -deg(9.0) * (st.toe[2] / (0.5 * s)));
                }
                worst = worst.max(rig.reach(&mut p, ids, Step { toe, ..st }));
            }
            p
        })
        .collect();
    (poses, worst)
}

/// Foot path at phase `u` (0 = touch down); `toe` is relative to rest.
fn foot(u: f32, s: f32, front: bool, hoof: bool, leg: f32) -> Step {
    let ease = |x: f32| {
        let x = x.clamp(0.0, 1.0);
        x * x * (3.0 - 2.0 * x)
    };
    let (start, end) = (deg(-14.0), deg(if front { 30.0 } else { 26.0 }));
    if u < DUTY {
        let x = u / DUTY;
        let lean = start + (end - start) * (0.45 * x + 0.55 * ease((x - 0.45) / 0.55));
        return Step { toe: [0.0, 0.0, 0.5 * s - s * x], lean, tip: 0.0 };
    }
    let w = (u - DUTY) / (1.0 - DUTY);
    // Hermite from the back to the front, leaving and landing at the
    // ground's speed.
    let v = -s * (1.0 - DUTY) / DUTY;
    let (w2, w3) = (w * w, w * w * w);
    let z = -0.5 * s * (2.0 * w3 - 3.0 * w2 + 1.0) + v * (w3 - 2.0 * w2 + w) + 0.5 * s * (3.0 * w2 - 2.0 * w3) + v * (w3 - w2);
    let bump = 16.0 * w2 * (1.0 - w) * (1.0 - w);
    let high = leg * if hoof { 0.20 } else { 0.19 };
    // The front paw hangs from the wrist: it stays under the forearm.
    let fold = deg(if front { 16.0 } else { 30.0 });
    let lean = end + (start - end) * ease(w) + fold * bump;
    let tip = deg(if front { 26.0 } else { 34.0 }) * (4.0 * w * (1.0 - w)) * (1.0 - w) * 1.6;
    Step { toe: [0.0, high * bump, z], lean, tip: tip * ease(w * 6.0) * ease((1.0 - w) * 3.0) }
}

const IDLE_KEYS: usize = 48;

fn idle_poses(rig: &Rig) -> Vec<Pose> {
    let l = rig.l;
    let legs = rig.legs();
    let (spine, neck, tail) = (rig.chain("spine"), rig.chain("neck"), rig.chain("tail"));
    let head = rig.find("head");
    let hoof = l.foot == Foot::Hoof;
    (0..IDLE_KEYS)
        .map(|i| {
            let t = i as f32 / IDLE_KEYS as f32;
            let mut p = Pose { rot: vec![ID; l.joints.len()], pelvis: [0.0; 3] };
            let breath = wave(2.0 * t);
            p.pelvis = [0.007 * wave(t), -0.006 + 0.004 * breath, 0.0];
            for &j in &spine {
                p.rot[j] = rot(0, deg(-0.5) * breath);
            }
            // A slow look to one side and back.
            let look = deg(9.0) * wave(t) * (0.6 + 0.4 * wave(t + 0.25));
            for &j in &neck {
                p.rot[j] = quat_mul(rot(1, 0.5 * look / neck.len() as f32), rot(0, deg(0.8) * breath));
            }
            p.rot[head] = quat_mul(rot(1, 0.7 * look), quat_mul(rot(2, deg(3.0) * wave(t - 0.1)), rot(0, deg(1.2) * wave(t + 0.4))));
            for (n, &j) in tail.iter().enumerate() {
                let amp = deg(if hoof { 3.0 } else { 7.0 });
                p.rot[j] = rot(1, amp * wave(2.0 * t - 0.11 * n as f32));
            }
            for (s, sx, at) in [("L", 1.0f32, 0.30f32), ("R", -1.0, 0.72)] {
                // One quick flick each.
                let f = 1.0 - ((t - at).abs() / 0.045).min(1.0);
                p.rot[rig.find(&format!("ear.{s}"))] = rot(2, sx * deg(-13.0) * f * f * (3.0 - 2.0 * f));
            }
            for (ids, _, _) in legs {
                let toe = l.joints[ids[3]].pos;
                rig.reach(&mut p, ids, Step { toe, lean: 0.0, tip: 0.0 });
            }
            p
        })
        .collect()
}

/// Poses at even times, closed into a loop of `secs`, as an action.
fn action(rig: &Rig, name: &str, poses: &[Pose], secs: f32) -> Action {
    let n = poses.len();
    let times: Vec<f32> = (0..=n).map(|i| secs * i as f32 / n as f32).collect();
    let mut channels = Vec::new();
    let mut put = |joint: usize, path: Path, width: usize, get: &dyn Fn(&Pose) -> Vec<f32>| {
        let mut curve = Curve::new(Interpolation::Linear, width);
        curve.times = times.clone();
        for i in 0..=n {
            curve.values.extend(get(&poses[i % n]));
        }
        if curve.values.chunks(width).all(|v| v.iter().zip(&curve.values[..width]).all(|(a, b)| (a - b).abs() < 1e-6)) {
            return;
        }
        if path == Path::Rotation {
            curve.make_quat_continuous();
        }
        channels.push(Channel { target: Target::Joint { skeleton: 0, joint }, path, curve });
    };
    let unit = rig.l.unit;
    put(rig.pelvis, Path::Translation, 3, &|p| p.pelvis.iter().map(|x| x * unit).collect());
    for j in 0..rig.l.joints.len() {
        put(j, Path::Rotation, 4, &|p| quat_normalize(p.rot[j]).to_vec());
    }
    Action { name: name.into(), channels }
}
