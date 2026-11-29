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
        }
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
}

impl Default for PhysicsOptions {
    fn default() -> Self {
        PhysicsOptions {
            gravity: 9.81,
            damping: 0.04,
            iterations: 8,
            substeps: 2,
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
    let mut clock = super::build::Clock::start();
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
        return rep;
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
    for (fi, pose) in clip.frames.iter().enumerate() {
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
            let cols: Vec<Collider> = colliders
                .head
                .iter()
                .map(|c| c.transformed(&p))
                .chain(colliders.body.iter().copied())
                .collect();
            for (ci, c) in chains.iter().enumerate() {
                let xs = &mut x[ci];
                let ps = &mut xp[ci];
                // Root (and its bind direction) follows the head.
                xs[0] = p.apply(c[0]);
                ps[0] = xs[0];
                for i in 1..xs.len() {
                    let v = scale(sub(xs[i], ps[i]), 1.0 - opts.damping);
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
    rep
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
