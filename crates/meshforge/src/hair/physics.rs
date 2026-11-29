//! Physics stability of hair chains: position-based verlet strands with
//! gravity, distance constraints and sphere/capsule collision against the
//! head (moving with it) and the shoulders (still), over a scripted head
//! motion clip. Real physics, not a procedural sway: every particle
//! integrates its own velocity.

use crate::math::{add, cross, dot, length, scale, sub, Point3, Vec3};

/// A collision shape.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Collider {
    /// Sphere.
    Sphere {
        /// Centre.
        center: Point3,
        /// Radius.
        radius: f32,
    },
    /// Capsule between two points.
    Capsule {
        /// One end of the axis.
        a: Point3,
        /// Other end.
        b: Point3,
        /// Radius.
        radius: f32,
    },
}

impl Collider {
    /// Pushes `p` out; returns the penetration depth before the push.
    fn resolve(&self, p: &mut Point3) -> f32 {
        let (c, r) = match *self {
            Collider::Sphere { center, radius } => (center, radius),
            Collider::Capsule { a, b, radius } => (super::geom::closest_on_seg(*p, a, b).0, radius),
        };
        let d = sub(*p, c);
        let l = length(d);
        if l >= r {
            return 0.0;
        }
        let n = if l > 1e-9 { scale(d, 1.0 / l) } else { [0.0, 1.0, 0.0] };
        *p = add(c, scale(n, r));
        r - l
    }

    fn transformed(&self, pose: &Pose) -> Collider {
        match *self {
            Collider::Sphere { center, radius } => Collider::Sphere {
                center: pose.apply(center),
                radius,
            },
            Collider::Capsule { a, b, radius } => Collider::Capsule {
                a: pose.apply(a),
                b: pose.apply(b),
                radius,
            },
        }
    }
}

/// Colliders: `head` ones move with the head, `body` ones stay put.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Colliders {
    /// Attached to the head.
    pub head: Vec<Collider>,
    /// Static (shoulders, torso).
    pub body: Vec<Collider>,
}

/// A rigid head pose: rotation (unit quaternion xyzw) about `pivot`, then
/// a translation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    /// Rotation, xyzw.
    pub rot: [f32; 4],
    /// Translation after the rotation.
    pub translation: Vec3,
    /// Rotation pivot (the neck).
    pub pivot: Point3,
}

fn qrot(q: [f32; 4], v: Vec3) -> Vec3 {
    let u = [q[0], q[1], q[2]];
    let t = scale(cross(u, v), 2.0);
    add(add(v, scale(t, q[3])), cross(u, t))
}

fn qmul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

fn qaxis(axis: Vec3, deg: f32) -> [f32; 4] {
    let h = deg.to_radians() * 0.5;
    let (s, c) = h.sin_cos();
    [axis[0] * s, axis[1] * s, axis[2] * s, c]
}

impl Pose {
    /// Applies the pose to a bind-pose point.
    pub fn apply(&self, p: Point3) -> Point3 {
        add(add(self.pivot, qrot(self.rot, sub(p, self.pivot))), self.translation)
    }
}

/// Head motion sampled at a fixed rate.
#[derive(Clone, Debug, PartialEq)]
pub struct HeadClip {
    /// Frame poses.
    pub frames: Vec<Pose>,
    /// Seconds per frame.
    pub dt: f32,
    /// First frame of the final hold (jitter is measured from 0.5 s after it).
    pub hold_from: usize,
    /// Body poses per frame for the `body` colliders (empty: they stay put).
    pub body: Vec<Pose>,
}

impl HeadClip {
    /// The scripted test clip (7 s at `fps`): settle 1 s, turn left 45
    /// degrees and right, nod 25 degrees down and up, three fast shakes
    /// of 20 degrees, a step forward and back, then a 2 s hold.
    pub fn scripted(pivot: Point3, fps: f32) -> HeadClip {
        let dt = 1.0 / fps;
        let n = (7.0 * fps) as usize;
        let mut frames = Vec::with_capacity(n);
        let ease = |x: f32| {
            let x = x.clamp(0.0, 1.0);
            x * x * (3.0 - 2.0 * x)
        };
        for i in 0..n {
            let t = i as f32 * dt;
            let mut yaw = 0.0;
            let mut pitch = 0.0;
            let mut fwd = 0.0;
            if (1.0..2.0).contains(&t) {
                yaw = 45.0 * ease((t - 1.0) * 2.0) - 90.0 * ease((t - 1.5) * 2.0);
            } else if (2.0..2.5).contains(&t) {
                yaw = -45.0 + 45.0 * ease((t - 2.0) * 2.0);
            } else if (2.5..3.5).contains(&t) {
                pitch = 25.0 * (std::f32::consts::PI * (t - 2.5)).sin();
            } else if (3.5..4.5).contains(&t) {
                yaw = 20.0 * (2.0 * std::f32::consts::PI * 3.0 * (t - 3.5)).sin();
            } else if (4.5..5.0).contains(&t) {
                fwd = 0.08 * (std::f32::consts::PI * (t - 4.5) * 2.0).sin();
            }
            let q = qmul(qaxis([0.0, 1.0, 0.0], yaw), qaxis([1.0, 0.0, 0.0], pitch));
            frames.push(Pose {
                rot: q,
                translation: [0.0, 0.0, fwd],
                pivot,
            });
        }
        HeadClip {
            frames,
            dt,
            hold_from: (5.0 * fps) as usize,
            body: Vec::new(),
        }
    }

    /// A run clip (6 s at `fps`), the head and body moving together: settle
    /// 1 s, accelerate to 3 m/s forward (+Z) over 0.6 s while leaning 10
    /// degrees in, run 3 s (a 2.8 Hz bounce of 3 cm, 1.4 Hz torso yaw of 6
    /// degrees and 1.5 cm side shift, the head counter-turning half of the
    /// yaw), stop over 0.6 s, hold 0.8 s. `run_window` gives the steady
    /// running frames.
    pub fn run(pivot: Point3, fps: f32) -> HeadClip {
        let dt = 1.0 / fps;
        let n = (6.0 * fps) as usize;
        let ease = |x: f32| {
            let x = x.clamp(0.0, 1.0);
            x * x * (3.0 - 2.0 * x)
        };
        let tau = 2.0 * std::f32::consts::PI;
        let (t0, t1, t2, t3) = (1.0f32, 1.6f32, 4.6f32, 5.2f32);
        let vmax = 3.0f32;
        let mut z = 0.0f32;
        let mut frames = Vec::with_capacity(n);
        let mut body = Vec::with_capacity(n);
        for i in 0..n {
            let t = i as f32 * dt;
            let speed = if t < t0 {
                0.0
            } else if t < t1 {
                vmax * ease((t - t0) / (t1 - t0))
            } else if t < t2 {
                vmax
            } else if t < t3 {
                vmax * (1.0 - ease((t - t2) / (t3 - t2)))
            } else {
                0.0
            };
            if i > 0 {
                z += speed * dt;
            }
            // Gait amplitude ramps in and out with the speed.
            let g = speed / vmax;
            let bounce = 0.015 * g * (1.0 - (tau * 2.8 * t).cos());
            let yaw = 6.0 * g * (tau * 1.4 * t).sin();
            let shift = 0.015 * g * (tau * 1.4 * t + 0.5 * std::f32::consts::PI).sin();
            let lean = 10.0 * g + 2.0 * g * (tau * 2.8 * t).sin();
            let qb = qmul(qaxis([0.0, 1.0, 0.0], yaw), qaxis([1.0, 0.0, 0.0], lean));
            let tb = [shift, bounce, z];
            let qh = qmul(qaxis([0.0, 1.0, 0.0], -0.5 * yaw), qaxis([1.0, 0.0, 0.0], -0.6 * lean));
            body.push(Pose { rot: qb, translation: tb, pivot });
            // Head = body then the neck's turn about the same pivot.
            frames.push(Pose {
                rot: qmul(qb, qh),
                translation: tb,
                pivot,
            });
        }
        HeadClip {
            frames,
            dt,
            hold_from: (t3 * fps) as usize,
            body,
        }
    }

    /// Frames of steady running in [`HeadClip::run`] (2.2 s to 4.4 s).
    pub fn run_window(&self) -> std::ops::Range<usize> {
        let f = |t: f32| ((t / self.dt) as usize).min(self.frames.len());
        f(2.2)..f(4.4)
    }
}

/// Solver settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhysicsOptions {
    /// Gravity (m/s^2, along -Y).
    pub gravity: f32,
    /// Velocity damping per step, 0..1.
    pub damping: f32,
    /// Constraint iterations per substep.
    pub iterations: u32,
    /// Substeps per clip frame.
    pub substeps: u32,
    /// Damp each particle's velocity relative to its chain root's (the air
    /// moves with the body) instead of its world velocity. For clips that
    /// travel, such as [`HeadClip::run`]: world damping would act as a
    /// head wind.
    pub root_frame_damping: bool,
}

impl Default for PhysicsOptions {
    fn default() -> Self {
        PhysicsOptions {
            gravity: 9.81,
            damping: 0.04,
            iterations: 8,
            substeps: 2,
            root_frame_damping: false,
        }
    }
}

/// Stability numbers of one run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PhysicsReport {
    /// Chains simulated.
    pub chains: u32,
    /// Particles (joints and tips).
    pub particles: u32,
    /// Clip frames.
    pub frames: u32,
    /// No chains: the style is rigid to the head (nothing to simulate).
    pub rigid: bool,
    /// Largest segment stretch over the clip, % of rest length.
    pub max_stretch_pct: f32,
    /// Mean segment stretch over the clip, %.
    pub mean_stretch_pct: f32,
    /// RMS second difference of particle positions over the hold (mm per
    /// frame^2): high means the chains shake while the head is still.
    pub jitter_mm: f32,
    /// Fastest particle at the end of the clip (mm/s).
    pub end_speed_mm_s: f32,
    /// Deepest particle left inside a collider after a step (mm).
    pub max_penetration_mm: f32,
    /// Finite everywhere, stretch under 10 % and settled (end speed under
    /// 50 mm/s).
    pub stable: bool,
    /// Wall time (ms; 0 on wasm32-unknown-unknown).
    pub ms: f32,
}

/// Simulates `chains` (bind-pose polylines, root first; the root follows
/// the head) over `clip`.
pub fn simulate(chains: &[Vec<Point3>], colliders: &Colliders, clip: &HeadClip, opts: &PhysicsOptions) -> PhysicsReport {
    simulate_traced(chains, colliders, clip, opts, false).0
}

/// As [`simulate`], also returning every chain's particles at every clip
/// frame (`frames[f][chain][particle]`) when `trace` is set. Chains with
/// fewer than 2 points are left out of both.
pub fn simulate_traced(
    chains: &[Vec<Point3>],
    colliders: &Colliders,
    clip: &HeadClip,
    opts: &PhysicsOptions,
    trace: bool,
) -> (PhysicsReport, Vec<Vec<Vec<Point3>>>) {
    let mut clock = super::build::Clock::start();
    let mut traced: Vec<Vec<Vec<Point3>>> = Vec::new();
    let chains: Vec<&Vec<Point3>> = chains.iter().filter(|c| c.len() >= 2).collect();
    let mut rep = PhysicsReport {
        chains: chains.len() as u32,
        particles: chains.iter().map(|c| c.len() as u32).sum(),
        frames: clip.frames.len() as u32,
        rigid: chains.is_empty(),
        stable: true,
        ..Default::default()
    };
    if chains.is_empty() || clip.frames.is_empty() {
        return (rep, traced);
    }
    let mut x: Vec<Vec<Point3>> = chains.iter().map(|c| c.to_vec()).collect();
    let mut xp = x.clone();
    let rest: Vec<Vec<f32>> = chains
        .iter()
        .map(|c| c.windows(2).map(|w| length(sub(w[1], w[0]))).collect())
        .collect();
    let sub_n = opts.substeps.max(1);
    let h = clip.dt / sub_n as f32;
    let g = [0.0, -opts.gravity * h * h, 0.0];
    let mut stretch_sum = 0.0f64;
    let mut stretch_n = 0u64;
    let mut hist: Vec<Vec<Vec<Point3>>> = Vec::new(); // hold frames
    let hold_start = (clip.hold_from + (0.5 / clip.dt) as usize).min(clip.frames.len());
    let mut prev_pose = clip.frames[0];
    let mut prev_body = clip.body.first().copied();
    for (fi, pose) in clip.frames.iter().enumerate() {
        let body_pose = clip.body.get(fi).copied();
        for s in 0..sub_n {
            // Interpolate the pose within the frame (rotation by nlerp).
            let a = (s + 1) as f32 / sub_n as f32;
            let mut q = [0.0f32; 4];
            let sign = if dot4(prev_pose.rot, pose.rot) < 0.0 { -1.0 } else { 1.0 };
            for k in 0..4 {
                q[k] = prev_pose.rot[k] * (1.0 - a) + pose.rot[k] * a * sign;
            }
            let ql = (q.iter().map(|v| v * v).sum::<f32>()).sqrt().max(1e-9);
            let q = q.map(|v| v / ql);
            let p = Pose {
                rot: q,
                translation: add(scale(prev_pose.translation, 1.0 - a), scale(pose.translation, a)),
                pivot: pose.pivot,
            };
            let bp = match (prev_body, body_pose) {
                (Some(a0), Some(b0)) => Some(lerp_pose(&a0, &b0, a)),
                _ => None,
            };
            let cols: Vec<Collider> = colliders
                .head
                .iter()
                .map(|c| c.transformed(&p))
                .chain(colliders.body.iter().map(|c| match &bp {
                    Some(b) => c.transformed(b),
                    None => *c,
                }))
                .collect();
            for (ci, c) in chains.iter().enumerate() {
                let xs = &mut x[ci];
                let ps = &mut xp[ci];
                // Root (and its bind direction) follows the head.
                let root_prev = xs[0];
                xs[0] = p.apply(c[0]);
                ps[0] = xs[0];
                let vr = if opts.root_frame_damping { sub(xs[0], root_prev) } else { [0.0; 3] };
                for i in 1..xs.len() {
                    let rel = sub(sub(xs[i], ps[i]), vr);
                    let v = add(vr, scale(rel, 1.0 - opts.damping));
                    ps[i] = xs[i];
                    xs[i] = add(add(xs[i], v), g);
                }
                for _ in 0..opts.iterations.max(1) {
                    for i in 1..xs.len() {
                        let d = sub(xs[i], xs[i - 1]);
                        let l = length(d).max(1e-9);
                        let corr = (l - rest[ci][i - 1]) / l;
                        if i == 1 {
                            xs[i] = sub(xs[i], scale(d, corr));
                        } else {
                            let half = scale(d, 0.5 * corr);
                            xs[i] = sub(xs[i], half);
                            xs[i - 1] = add(xs[i - 1], half);
                        }
                    }
                    for i in 1..xs.len() {
                        for col in &cols {
                            col.resolve(&mut xs[i]);
                        }
                    }
                }
                for i in 1..xs.len() {
                    let mut pen = 0.0f32;
                    for col in &cols {
                        let mut q = xs[i];
                        pen = pen.max(col.resolve(&mut q));
                    }
                    rep.max_penetration_mm = rep.max_penetration_mm.max(pen * 1e3);
                }
            }
        }
        prev_pose = *pose;
        prev_body = body_pose;
        if trace {
            traced.push(x.clone());
        }
        for (ci, xs) in x.iter().enumerate() {
            for i in 1..xs.len() {
                let l = length(sub(xs[i], xs[i - 1]));
                let r = rest[ci][i - 1].max(1e-9);
                let st = ((l / r) - 1.0).abs() * 100.0;
                if !st.is_finite() {
                    rep.stable = false;
                }
                rep.max_stretch_pct = rep.max_stretch_pct.max(st);
                stretch_sum += st as f64;
                stretch_n += 1;
            }
        }
        if fi >= hold_start {
            hist.push(x.clone());
        }
    }
    rep.mean_stretch_pct = (stretch_sum / stretch_n.max(1) as f64) as f32;
    let mut acc = 0.0f64;
    let mut n = 0u64;
    for w in hist.windows(3) {
        for ci in 0..x.len() {
            for i in 1..x[ci].len() {
                let a = w[0][ci][i];
                let b = w[1][ci][i];
                let c = w[2][ci][i];
                let d = [c[0] - 2.0 * b[0] + a[0], c[1] - 2.0 * b[1] + a[1], c[2] - 2.0 * b[2] + a[2]];
                acc += (dot(d, d) as f64) * 1e6;
                n += 1;
            }
        }
    }
    rep.jitter_mm = (acc / n.max(1) as f64).sqrt() as f32;
    let mut vmax = 0.0f32;
    for ci in 0..x.len() {
        for i in 1..x[ci].len() {
            vmax = vmax.max(length(sub(x[ci][i], xp[ci][i])) / h);
        }
    }
    rep.end_speed_mm_s = vmax * 1e3;
    rep.stable = rep.stable && rep.max_stretch_pct < 10.0 && rep.end_speed_mm_s < 50.0;
    let mut t = Vec::new();
    clock.lap("physics", &mut t);
    rep.ms = t.first().map(|x| x.1).unwrap_or(0.0);
    (rep, traced)
}

/// Pose between `a` and `b` (rotation by nlerp, translation linear).
pub(crate) fn lerp_pose(a: &Pose, b: &Pose, t: f32) -> Pose {
    let sign = if dot4(a.rot, b.rot) < 0.0 { -1.0 } else { 1.0 };
    let mut q = [0.0f32; 4];
    for k in 0..4 {
        q[k] = a.rot[k] * (1.0 - t) + b.rot[k] * t * sign;
    }
    let ql = (q.iter().map(|v| v * v).sum::<f32>()).sqrt().max(1e-9);
    Pose {
        rot: q.map(|v| v / ql),
        translation: add(scale(a.translation, 1.0 - t), scale(b.translation, t)),
        pivot: b.pivot,
    }
}

/// Rotates `v` by the unit quaternion `q` (xyzw).
pub fn rotate(q: [f32; 4], v: Vec3) -> Vec3 {
    qrot(q, v)
}

fn dot4(a: [f32; 4], b: [f32; 4]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hanging_chain_is_stable_and_collides() {
        // A chain from the top of a unit-ish head, draped over the back.
        let c = [0.0, 0.0, 0.0];
        let r = 0.1;
        let chain: Vec<Point3> = (0..6)
            .map(|i| {
                let a = i as f32 * 0.35;
                [0.0, (r + 0.005) * a.cos(), -(r + 0.005) * a.sin()]
            })
            .collect();
        let cols = Colliders {
            head: vec![Collider::Sphere { center: c, radius: r }],
            body: vec![],
        };
        let clip = HeadClip::scripted([0.0, -0.1, 0.0], 60.0);
        let rep = simulate(&[chain], &cols, &clip, &PhysicsOptions::default());
        assert!(rep.stable, "{rep:?}");
        assert!(rep.max_stretch_pct < 5.0, "{rep:?}");
        assert!(rep.max_penetration_mm < 2.0, "{rep:?}");
        assert!(rep.jitter_mm < 0.5, "{rep:?}");
        assert!(!rep.rigid);
    }

    #[test]
    fn no_chains_is_rigid() {
        let rep = simulate(&[], &Colliders::default(), &HeadClip::scripted([0.0; 3], 30.0), &PhysicsOptions::default());
        assert!(rep.rigid && rep.stable);
    }
}
