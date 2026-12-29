//! Inverse kinematics on a chain of joints.
//!
//! * One or two free joints: closed form (a swing; the law of cosines).
//!   A straight one without a pole bends about its first joint's X axis
//!   ([`hinge_of`]), swung to the target with the chain.
//! * Longer free chains out of reach: the straight chain towards the target.
//! * Everything else: damped least squares (Levenberg-Marquardt) on the
//!   joint rotations. Free joints turn about any axis; joints with limits
//!   turn about their own X, Y and Z (Euler angles, X then Y then Z) and
//!   stay within them (an active set of the axes that sit on a limit).
//!   Only a step that brings the tip closer is taken, so a target that
//!   cannot be reached ends at a nearby closest pose instead of shaking.
//!   Method: Buss, "Introduction to Inverse Kinematics with Jacobian
//!   Transpose, Pseudoinverse and Damped Least Squares methods" (2004);
//!   Marquardt (1963).

use super::xform::*;

/// Per axis `[min, max]` radians (`None`: any angle).
pub(crate) type AxisLimits = [Option<(f64, f64)>; 3];

/// A chain in its pose before IK. Joint `i` sits at `p[i]` and carries
/// `p[i + 1]`; `p[n]` is the tip.
pub(crate) struct Chain {
    pub(crate) p: Vec<V3>,
    /// Rotation of each joint.
    pub(crate) w: Vec<M3>,
    /// Rotation of each joint's rest frame relative to its parent's
    /// rotation (joint 0: absolute).
    pub(crate) rest: Vec<M3>,
    pub(crate) limits: Vec<Option<AxisLimits>>,
}

pub(crate) struct Goal {
    pub(crate) target: V3,
    pub(crate) pole: Option<V3>,
    pub(crate) pole_angle: f64,
    pub(crate) max_stretch: f64,
    pub(crate) iterations: u32,
    /// Distance; `None`: 1e-5 of the chain's length.
    pub(crate) tolerance: Option<f64>,
}

/// What each joint turns by (applied to its pose before IK, about itself),
/// and how much every segment stretches.
pub(crate) struct Solution {
    pub(crate) turn: Vec<M3>,
    pub(crate) stretch: f64,
    pub(crate) iterations: u32,
}

impl Chain {
    fn segments(&self) -> Vec<V3> {
        self.p.windows(2).map(|w| sub(w[1], w[0])).collect()
    }

    /// Whether two or more segments lie on one line, as far as the solver
    /// tells ([`STRAIGHT`]).
    pub(crate) fn is_straight(&self) -> bool {
        let s = self.segments();
        let s: Vec<V3> = s.into_iter().filter(|&s| len(s) > 0.0).collect();
        s.len() > 1 && s.windows(2).all(|w| self.in_line(w[0], w[1]))
    }

    /// Whether the segments `a` and `b` (not zero) lie on one line, but for
    /// rounding.
    fn in_line(&self, a: V3, b: V3) -> bool {
        let (la, lb) = (len(a), len(b));
        let bend = cross(mul(a, 1.0 / la), mul(b, 1.0 / lb));
        let slack = rounding(&self.p) * (1.0 / la + 1.0 / lb);
        dot(bend, bend) < STRAIGHT.max(slack * slack)
    }

    /// Joint positions after `turn` and `stretch`.
    pub(crate) fn positions(&self, turn: &[M3], stretch: f64) -> Vec<V3> {
        let mut out = Vec::with_capacity(self.p.len());
        out.push(self.p[0]);
        for (i, s) in self.segments().into_iter().enumerate() {
            out.push(add(out[i], mul(m3_vec(&turn[i], s), stretch)));
        }
        out
    }
}

pub(crate) fn solve(c: &Chain, g: &Goal) -> Solution {
    let n = c.w.len();
    let segs = c.segments();
    let total: f64 = segs.iter().map(|&s| len(s)).sum();
    let still = Solution {
        turn: vec![I3; n],
        stretch: 1.0,
        iterations: 0,
    };
    if total <= 0.0 || !total.is_finite() || !g.target.iter().all(|x| x.is_finite()) {
        return still;
    }
    let to = sub(g.target, c.p[0]);
    let d = len(to);
    let free = c.limits.iter().all(Option::is_none);
    let stretch = if free && d > total {
        (d / total).min(g.max_stretch).max(1.0)
    } else {
        1.0
    };
    if free && n == 2 && segs.iter().all(|&s| len(s) > 0.0) {
        return Solution {
            turn: two_bone(c, g, stretch),
            stretch,
            iterations: 0,
        };
    }
    if free && (n == 1 || d >= total) {
        // A single joint points at the target; a chain out of reach is
        // straight.
        let Some(u) = unit(to) else { return still };
        let mut turn = Vec::with_capacity(n);
        let mut acc = match unit(sub(c.p[n], c.p[0])) {
            Some(a) => swing(a, u, c.w[0][0]),
            None => I3,
        };
        for (i, &s) in segs.iter().enumerate() {
            if let Some(a) = unit(m3_vec(&acc, s)) {
                acc = m3_mul(&swing(a, u, m3_vec(&acc, c.w[i][0])), &acc);
            }
            turn.push(acc);
        }
        return Solution {
            turn,
            stretch,
            iterations: 0,
        };
    }
    let tol = g.tolerance.unwrap_or(1e-5 * total);
    let (mut turn, iterations) = damped(c, g.target, tol, total, g.iterations);
    if let Some(pole) = g.pole {
        roll_to_pole(c, &mut turn, pole, g.pole_angle);
    }
    Solution {
        turn,
        stretch: 1.0,
        iterations,
    }
}

/// Squared sine below which a chain counts as straight (1e-5 of a turn), or
/// more where `f32` joint positions round to more than that ([`rounding`]),
/// so that rounding never picks the side it bends to.
const STRAIGHT: f64 = 1e-10;

/// How far apart rounding to `f32` can move two of the points `p`.
fn rounding(p: &[V3]) -> f64 {
    let far = p.iter().flatten().fold(0.0f64, |m, x| m.max(x.abs()));
    // Half a last bit per coordinate and point: 2 sqrt(3) 2^-24.
    2.1e-7 * far
}

/// The axis a straight chain along `along` bends about: the X axis of its
/// first joint `w`, or the Y axis when the chain runs along X (within 6
/// degrees), made perpendicular to the chain.
fn hinge_of(along: V3, w: &M3) -> V3 {
    let x = across(w[0], along);
    perpendicular(along, w[usize::from(dot(x, x) < 0.01)])
}

/// The closed form for two free joints: the tip on the target (or on the
/// line to it when out of reach), the middle joint in the plane of the
/// pole, or in the plane the chain bends in now, swung to the target.
fn two_bone(c: &Chain, g: &Goal, stretch: f64) -> Vec<M3> {
    let (pa, pb, pc) = (c.p[0], c.p[1], c.p[2]);
    let (ab, bc) = (sub(pb, pa), sub(pc, pb));
    let (a, b) = (len(ab) * stretch, len(bc) * stretch);
    // `segs` are not zero (checked by the caller).
    let (uab, ubc) = (mul(ab, stretch / a), mul(bc, stretch / b));
    let to = sub(g.target, pa);
    let now = unit(sub(pc, pa)).unwrap_or(uab);
    let u = unit(to).unwrap_or(now);
    let d = len(to).clamp((a - b).abs(), a + b);
    let ca = if d > 0.0 {
        (((a - b) * (a + b) / d + d) / (2.0 * a)).clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let sa = ((1.0 - ca) * (1.0 + ca)).sqrt();

    let bent_now = cross(uab, ubc);
    let straight = c.in_line(ab, bc);
    // The side the middle joint goes to.
    let from_pole = g.pole.and_then(|p| {
        let q = sub(p, pa);
        let v = across(q, u);
        (dot(v, v) > 1e-18 * dot(q, q)).then(|| unit(v)).flatten()
    });
    let v = from_pole
        .or_else(|| {
            if straight {
                return None;
            }
            let side = m3_vec(&swing(now, u, c.w[0][0]), across(uab, now));
            unit(across(side, u))
        })
        .unwrap_or_else(|| {
            let hinge = hinge_of(now, &c.w[0]);
            cross(u, m3_vec(&swing(now, u, hinge), hinge))
        });
    let v = if g.pole_angle != 0.0 && from_pole.is_some() {
        m3_vec(&axis_angle(u, g.pole_angle), v)
    } else {
        v
    };
    let nab = add(mul(u, ca), mul(v, sa));
    let mid = mul(nab, a);
    let nbc = unit(sub(mul(u, d), mid)).unwrap_or(mul(nab, -1.0));
    // The hinge axis (the chain's plane) before and after.
    let hinge = cross(v, u);
    if straight {
        let ta = swing(uab, nab, hinge);
        let bend = libm::atan2(dot(cross(nab, nbc), hinge), dot(nab, nbc));
        // Keep whatever bend is left of a nearly straight chain exact.
        let tb = m3_mul(&axis_angle(hinge, bend), &ta);
        let fix = unit(m3_vec(&tb, ubc)).map_or(I3, |x| swing(x, nbc, hinge));
        return vec![ta, m3_mul(&fix, &tb)];
    }
    let old = unit(bent_now).unwrap_or(hinge);
    let turn = |from: V3, to: V3| m3_mul(&frame(to, hinge), &m3_t(&frame(from, old)));
    vec![turn(uab, nab), turn(ubc, nbc)]
}

/// Turns the whole chain about the line from its first joint to its tip so
/// that the second joint lies on the pole's side.
fn roll_to_pole(c: &Chain, turn: &mut [M3], pole: V3, angle: f64) {
    let p = c.positions(turn, 1.0);
    let n = p.len() - 1;
    let Some(u) = unit(sub(p[n], p[0])) else {
        return;
    };
    let (s, q) = (sub(p[1], p[0]), sub(pole, p[0]));
    let (a, b) = (across(s, u), across(q, u));
    if dot(a, a) <= 1e-18 * dot(s, s) || dot(b, b) <= 1e-18 * dot(q, q) {
        return;
    }
    let roll = axis_angle(u, libm::atan2(dot(cross(a, b), u), dot(a, b)) + angle);
    for t in turn {
        *t = m3_mul(&roll, t);
    }
}

/// Pose of the chain while solving: joint `i`'s rotation relative to its
/// rest frame, as a matrix (free) or as Euler angles within limits.
#[derive(Clone)]
struct State {
    q: Vec<M3>,
    e: Vec<V3>,
    w: Vec<M3>,
    p: Vec<V3>,
    err: f64,
}

struct Solver<'a> {
    c: &'a Chain,
    /// Segments in their joint's own frame.
    seg: Vec<V3>,
    target: V3,
}

impl Solver<'_> {
    fn forward(&self, s: &mut State) {
        let mut parent = I3;
        for i in 0..self.c.w.len() {
            if self.c.limits[i].is_some() {
                s.q[i] = from_euler(s.e[i]);
            }
            s.w[i] = m3_mul(&m3_mul(&parent, &self.c.rest[i]), &s.q[i]);
            s.p[i + 1] = add(s.p[i], m3_vec(&s.w[i], self.seg[i]));
            parent = s.w[i];
        }
        s.err = len(sub(self.target, s.p[self.c.w.len()]));
    }

    /// World rotation of joint `i`'s rest frame.
    fn rest_frame(&self, s: &State, i: usize) -> M3 {
        if i == 0 {
            self.c.rest[0]
        } else {
            m3_mul(&s.w[i - 1], &self.c.rest[i])
        }
    }

    /// Moves a stuck chain off a singular pose: an arch of `angle` about
    /// `axis` for free joints, towards the middle of their range for the
    /// others.
    fn kick(&self, s: &mut State, axis: V3, angle: f64) {
        let n = self.c.w.len();
        // At most about one radian of arch over the whole chain.
        let bend = angle * (4.0 / n as f64).min(1.0);
        let frames: Vec<M3> = (0..n).map(|i| self.rest_frame(s, i)).collect();
        for i in 0..n {
            match &self.c.limits[i] {
                None => {
                    let a = if i == 0 && n > 1 {
                        -0.5 * bend * (n - 1) as f64
                    } else {
                        bend
                    };
                    let u = m3_tvec(&frames[i], axis);
                    s.q[i] = m3_mul(&axis_angle(u, a), &s.q[i]);
                }
                Some(l) => {
                    for k in 0..3 {
                        let (lo, hi) = l[k].unwrap_or((s.e[i][k] - 4.0, s.e[i][k] + 4.0));
                        let to_mid = 0.5 * (lo + hi) - s.e[i][k];
                        let by = if to_mid.abs() < 0.5 * angle.abs() {
                            angle
                        } else {
                            to_mid.clamp(-angle.abs(), angle.abs())
                        };
                        s.e[i][k] = (s.e[i][k] + by).clamp(lo, hi);
                    }
                }
            }
        }
        self.forward(s);
    }
}

/// Solves `(a + lambda I) y = e` for symmetric positive `a`.
fn solve3(a: &M3, lambda: f64, e: V3) -> Option<V3> {
    let mut m = *a;
    for i in 0..3 {
        m[i][i] += lambda;
    }
    let c = [cross(m[1], m[2]), cross(m[2], m[0]), cross(m[0], m[1])];
    let det = dot(m[0], c[0]);
    if det == 0.0 || !det.is_finite() {
        return None;
    }
    let y = c.map(|x| dot(x, e) / det);
    y.iter().all(|x| x.is_finite()).then_some(y)
}

fn damped(c: &Chain, target: V3, tol: f64, total: f64, iterations: u32) -> (Vec<M3>, u32) {
    /// Largest turn of a joint in one step, radians.
    const MAX_STEP: f64 = 1.0;
    const KICKS: u32 = 3;
    let n = c.w.len();
    let sv = Solver {
        c,
        seg: c
            .segments()
            .iter()
            .zip(&c.w)
            .map(|(&s, w)| m3_tvec(w, s))
            .collect(),
        target,
    };
    let mut s = State {
        q: Vec::with_capacity(n),
        e: vec![[0.0; 3]; n],
        w: c.w.clone(),
        p: c.p.clone(),
        err: 0.0,
    };
    for i in 0..n {
        let q = m3_mul(&m3_t(&sv.rest_frame(&s, i)), &c.w[i]);
        if let Some(l) = &c.limits[i] {
            let mut e = to_euler(&q);
            for k in 0..3 {
                if let Some((lo, hi)) = l[k] {
                    e[k] = e[k].clamp(lo, hi);
                }
            }
            s.e[i] = e;
        }
        s.q.push(q);
    }
    sv.forward(&mut s);

    let mut best = s.clone();
    let mut mu = 1e-3;
    let mut kicks = 0;
    let mut it = 0;
    // A straight chain with the target on its own line: only rounding would
    // say where to bend, so it starts from an arch.
    if n > 1 && s.err > tol {
        if let Some(along) = unit(sub(s.p[n], s.p[0])) {
            // Both `x` and the line are rounded.
            let slack = 2.0 * rounding(&s.p);
            let on_line = |x: V3, size: f64| {
                let a = across(x, along);
                dot(a, a) < (STRAIGHT * size * size).max(slack * slack)
            };
            if on_line(sub(target, s.p[0]), total)
                && s.p.windows(2).all(|w| {
                    let d = sub(w[1], w[0]);
                    on_line(d, len(d))
                })
            {
                let hinge = hinge_of(along, &s.w[0]);
                sv.kick(&mut s, hinge, 0.25);
                kicks = 1;
            }
        }
    }
    // Scratch: per limited joint the world axis columns, and what is held.
    let mut cols = vec![[[0.0f64; 3]; 3]; n];
    let mut held = vec![[false; 3]; n];
    while it < iterations && s.err > tol {
        it += 1;
        let tip = s.p[n];
        let e = sub(target, tip);
        for i in 0..n {
            let Some(l) = &c.limits[i] else { continue };
            let f = sv.rest_frame(&s, i);
            let r = sub(tip, s.p[i]);
            let (sy, cy) = (libm::sin(s.e[i][1]), libm::cos(s.e[i][1]));
            let (sz, cz) = (libm::sin(s.e[i][2]), libm::cos(s.e[i][2]));
            let axes = [[cy * cz, cy * sz, -sy], [-sz, cz, 0.0], [0.0, 0.0, 1.0]];
            for k in 0..3 {
                cols[i][k] = cross(m3_vec(&f, axes[k]), r);
                held[i][k] = l[k].is_some_and(|(lo, hi)| hi <= lo);
            }
        }
        // The step, with every axis that would leave its range held. Each
        // pass holds at least one more; long chains stop at 64 (what is left
        // is clamped below).
        let mut y;
        let mut size;
        let mut passes = 0;
        loop {
            passes += 1;
            let mut a = [[0.0f64; 3]; 3];
            for i in 0..n {
                if c.limits[i].is_none() {
                    let r = sub(tip, s.p[i]);
                    let rr = dot(r, r);
                    for x in 0..3 {
                        for z in 0..3 {
                            a[x][z] += if x == z { rr } else { 0.0 } - r[x] * r[z];
                        }
                    }
                } else {
                    for k in 0..3 {
                        if !held[i][k] {
                            let v = cols[i][k];
                            for x in 0..3 {
                                for z in 0..3 {
                                    a[x][z] += v[x] * v[z];
                                }
                            }
                        }
                    }
                }
            }
            let trace = a[0][0] + a[1][1] + a[2][2];
            y = if trace > 1e-24 * total * total {
                solve3(&a, mu * trace, e).unwrap_or([0.0; 3])
            } else {
                [0.0; 3]
            };
            size = 0.0f64;
            let mut again = false;
            for i in 0..n {
                match &c.limits[i] {
                    None => size = size.max(len(cross(sub(tip, s.p[i]), y))),
                    Some(l) => {
                        for k in 0..3 {
                            if held[i][k] {
                                continue;
                            }
                            let de = dot(cols[i][k], y);
                            if let Some((lo, hi)) = l[k] {
                                let at = s.e[i][k];
                                if (de > 0.0 && at >= hi) || (de < 0.0 && at <= lo) {
                                    held[i][k] = true;
                                    again = true;
                                    continue;
                                }
                            }
                            size = size.max(de.abs());
                        }
                    }
                }
            }
            if !again || passes == 64 {
                break;
            }
        }
        let scale = if size > MAX_STEP {
            MAX_STEP / size
        } else {
            1.0
        };
        let mut t = s.clone();
        for i in 0..n {
            match &c.limits[i] {
                None => {
                    let dw = mul(cross(sub(tip, s.p[i]), y), scale);
                    if let Some(u) = unit(dw) {
                        let u = m3_tvec(&sv.rest_frame(&s, i), u);
                        t.q[i] = m3_mul(&axis_angle(u, len(dw)), &s.q[i]);
                    }
                }
                Some(l) => {
                    for k in 0..3 {
                        if held[i][k] {
                            continue;
                        }
                        let x = s.e[i][k] + scale * dot(cols[i][k], y);
                        t.e[i][k] = l[k].map_or(x, |(lo, hi)| x.clamp(lo, hi));
                    }
                }
            }
        }
        sv.forward(&mut t);
        let gain = s.err - t.err;
        let mut stuck = false;
        if gain > 0.0 {
            s = t;
            mu = (mu * 0.1).max(1e-12);
            stuck = gain < 1e-4 * tol && s.err > tol;
        } else {
            mu = (mu * 10.0).max(1e-6);
            stuck |= mu > 1e6 || size == 0.0;
        }
        if stuck {
            if s.err < best.err {
                best = s.clone();
            }
            if kicks == KICKS {
                break;
            }
            // Try again from an arched pose (a straight chain has no first
            // order way to get shorter).
            s = best.clone();
            let along = unit(sub(s.p[n], s.p[0])).unwrap_or(I3[0]);
            let x = hinge_of(along, &s.w[0]);
            let axis = if kicks == 1 { cross(along, x) } else { x };
            sv.kick(&mut s, axis, if kicks == 2 { -0.5 } else { 0.25 });
            kicks += 1;
            mu = 1e-3;
        }
    }
    // A kicked chain replaces the first answer only when clearly closer.
    if s.err <= tol || s.err < best.err - tol {
        best = s;
    }
    let turn = (0..n).map(|i| m3_mul(&best.w[i], &m3_t(&c.w[i]))).collect();
    (turn, it)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chain(p: &[V3], limits: Vec<Option<AxisLimits>>) -> Chain {
        let n = p.len() - 1;
        Chain {
            p: p.to_vec(),
            w: vec![I3; n],
            rest: vec![I3; n],
            limits,
        }
    }

    fn goal(target: V3) -> Goal {
        Goal {
            target,
            pole: None,
            pole_angle: 0.0,
            max_stretch: 1.0,
            iterations: 200,
            tolerance: Some(1e-7),
        }
    }

    fn run(c: &Chain, g: &Goal) -> (Vec<V3>, u32) {
        let s = solve(c, g);
        for t in &s.turn {
            assert!((m3_det(t) - 1.0).abs() < 1e-9);
            let i = m3_mul(&m3_t(t), t);
            assert!((0..3).all(|k| len(sub(i[k], I3[k])) < 1e-9));
        }
        (c.positions(&s.turn, s.stretch), s.iterations)
    }

    #[test]
    fn two_bones_match_the_law_of_cosines() {
        let c = chain(&[[0.0; 3], [0.0, 1.0, 0.1], [0.0, 1.8, 0.0]], vec![None; 2]);
        let (a, b) = (len(c.p[1]), len(sub(c.p[2], c.p[1])));
        for t in [
            [0.3, 0.9, 0.4],
            [1.0, -0.2, 0.7],
            [0.0, 1.2, 0.0],
            [-0.5, 0.2, 0.3],
        ] {
            for pole in [None, Some([2.0, 0.3, 5.0]), Some([-3.0, 1.0, -0.4])] {
                let g = Goal { pole, ..goal(t) };
                let (p, _) = run(&c, &g);
                assert!(len(sub(p[2], t)) < 1e-12, "{t:?} {pole:?}: {p:?}");
                let d = len(t);
                let ca = (a * a + d * d - b * b) / (2.0 * a * d);
                let u = unit(t).unwrap();
                assert!((dot(p[1], u) - a * ca).abs() < 1e-12);
                if let Some(q) = pole {
                    // The middle joint is in the half plane of the pole.
                    let (x, y) = (across(p[1], u), across(q, u));
                    assert!(len(cross(x, y)) < 1e-9 * len(y) && dot(x, y) > 0.0);
                }
            }
        }
    }

    #[test]
    fn two_bones_at_the_edges_of_reach() {
        let bent = chain(&[[0.0; 3], [0.0, 1.0, 0.0], [0.0, 1.0, 1.0]], vec![None; 2]);
        let straight = chain(&[[0.0; 3], [0.0, 1.0, 0.0], [0.0, 2.0, 0.0]], vec![None; 2]);
        for c in [&bent, &straight] {
            for t in [
                [0.0, 9.0, 0.0],
                [0.0, -9.0, 0.0],
                [3.0, 4.0, 5.0],
                [0.0, 2.0, 0.0],
            ] {
                let (p, _) = run(c, &goal(t));
                let u = unit(t).unwrap();
                assert!(len(sub(p[1], u)) < 1e-7, "{t:?}: {p:?}");
                assert!(len(sub(p[2], mul(u, 2.0))) < 1e-7);
            }
            // On top of the first joint, and just off it.
            for t in [[0.0; 3], [0.0, 1e-9, 0.0], [0.0, 1.0, 0.0]] {
                let (p, _) = run(c, &goal(t));
                assert!(len(sub(p[2], t)) < 1e-9, "{t:?}: {p:?}");
            }
        }
        // Unequal bones cannot fold to nothing.
        let c = chain(
            &[[0.0; 3], [0.0, 1.0, 0.0], [0.0, 1.0, 0.25]],
            vec![None; 2],
        );
        let (p, _) = run(&c, &goal([0.1, 0.0, 0.0]));
        assert!((len(p[2]) - 0.75).abs() < 1e-12 && p[2][0] > 0.0);
    }

    /// A straight limb without a pole bends to the same side whatever
    /// direction it was built in: positions rounded to `f32` do not choose.
    #[test]
    fn rounding_never_picks_the_side() {
        let round = |p: V3| p.map(|x| f64::from(x as f32));
        // A T-pose arm along its first joint's X axis, and one across it.
        for (arm, hinge) in [(I3[0], I3[1]), (I3[1], I3[0]), (I3[2], I3[0])] {
            for n in [2usize, 3, 5] {
                for k in 0..720 {
                    let yaw = axis_angle([0.0, 1.0, 0.0], k as f64 * 0.5f64.to_radians());
                    let tilt = axis_angle(I3[0], (k % 7) as f64 * 0.11);
                    let turn = m3_mul(&yaw, &tilt);
                    let at = |p: V3| round(add([0.3, 1.4, -0.7], m3_vec(&turn, p)));
                    let p: Vec<V3> = (0..=n)
                        .map(|i| at(mul(arm, 0.2 + 0.31 * i as f64)))
                        .collect();
                    let mut c = chain(&p, vec![None; n]);
                    c.w = vec![turn; n];
                    c.rest = (0..n).map(|i| if i == 0 { turn } else { I3 }).collect();
                    // Nearer on its own line, and off to a side.
                    let side = cross(hinge, arm);
                    let l = 0.31 * n as f64;
                    for (along, off) in [(0.6, 0.0), (0.5, 0.4), (0.5, -0.4)] {
                        let t = add(mul(arm, 0.2 + along * l), mul(side, off * l));
                        let (q, _) = run(&c, &goal(at(t)));
                        assert!(len(sub(q[n], at(t))) < 1e-6, "{n} {k} {off}");
                        // In the plane across the hinge.
                        let h = m3_vec(&turn, hinge);
                        for x in &q {
                            let d = dot(sub(*x, p[0]), h).abs();
                            assert!(d < 1e-4, "{arm:?} {n} {k} {off}: {d}");
                        }
                        if n == 2 || off == 0.0 {
                            // The first joint turns back, the others on.
                            let v = sub(q[1], p[0]);
                            let to = sub(at(t), p[0]);
                            assert!(dot(cross(to, v), h) < 0.0, "{arm:?} {n} {k} {off}");
                        }
                    }
                }
            }
        }
    }

    /// How often straight limbs of `n` bones of one length, at a distance
    /// from the origin and in many directions, do not bend to the side of
    /// their hinge, and how often they do not count as straight, in percent.
    fn wrong_side(n: usize, bone: f64, distance: f64) -> (f64, f64) {
        let round = |p: V3| p.map(|x| f64::from(x as f32));
        let (mut wrong, mut bent, mut all) = (0, 0, 0);
        for (arm, hinge) in [(I3[0], I3[1]), (I3[1], I3[0]), (I3[2], I3[0])] {
            for k in 0..240 {
                let yaw = axis_angle(I3[1], f64::from(k) * 1.5f64.to_radians());
                let turn = m3_mul(&yaw, &axis_angle(I3[0], f64::from(k % 7) * 0.11));
                let from = m3_vec(
                    &axis_angle(I3[2], f64::from(k) * 0.37),
                    [distance, 0.0, 0.0],
                );
                let at = |x: f64| round(add(from, m3_vec(&turn, mul(arm, x))));
                let p: Vec<V3> = (0..=n).map(|i| at(bone * i as f64)).collect();
                let mut c = chain(&p, vec![None; n]);
                c.w = vec![turn; n];
                c.rest = (0..n).map(|i| if i == 0 { turn } else { I3 }).collect();
                let target = at(0.6 * bone * n as f64);
                let g = Goal {
                    tolerance: None,
                    ..goal(target)
                };
                let q = c.positions(&solve(&c, &g).turn, 1.0);
                // How far the first bone goes along the hinge: none.
                let v = unit(sub(q[1], q[0])).unwrap();
                let h = m3_vec(&turn, hinge);
                let side = dot(cross(sub(target, q[0]), v), h) / len(sub(target, q[0]));
                all += 1;
                wrong += u32::from(side > -0.1 || dot(v, h).abs() > 0.05);
                bent += u32::from(!c.is_straight());
            }
        }
        let percent = |x: u32| 100.0 * f64::from(x) / f64::from(all);
        (percent(wrong), percent(bent))
    }

    /// Short bones far away: positions are `f32`, so there a straight limb
    /// is off its line by more than near the origin.
    #[test]
    fn rounding_never_picks_the_side_far_from_the_origin() {
        let mut bad = Vec::new();
        for n in [2, 4] {
            for bone in [0.05, 0.1, 0.25, 0.5, 1.0] {
                let row = [0.0, 1.0, 3.0, 10.0, 30.0, 100.0].map(|d| {
                    let r = wrong_side(n, bone, d);
                    if r != (0.0, 0.0) {
                        bad.push((n, bone, d, r));
                    }
                    format!("{:5.1} ({:5.1})", r.0, r.1)
                });
                println!("SIDE {n} bones of {bone:4} m, wrong side % (not straight %) at 0 1 3 10 30 100 m: {}", row.join(" "));
            }
        }
        assert!(bad.is_empty(), "{bad:?}");
    }

    #[test]
    fn long_chains_reach_and_go_straight() {
        for n in [3usize, 5, 12, 40] {
            for wavy in [0.0, 0.1] {
                let p: Vec<V3> = (0..=n)
                    .map(|i| [wavy * (i % 2) as f64, i as f64, 0.0])
                    .collect();
                let c = chain(&p, vec![None; n]);
                let l = n as f64;
                for t in [
                    [0.3 * l, 0.4 * l, 0.2 * l],
                    [0.0, 0.6 * l, 0.0],
                    [0.0, 0.05 * l, 0.0],
                    [-0.4 * l, -0.5 * l, 0.1 * l],
                    [0.0, 0.98 * l, 0.1 * l],
                ] {
                    let (q, it) = run(&c, &goal(t));
                    assert!(
                        len(sub(q[n], t)) <= 1e-7,
                        "{n} {wavy} {t:?}: {it} {:?}",
                        q[n]
                    );
                }
                let (q, _) = run(&c, &goal([0.0, 3.0 * l, 4.0 * l]));
                for (i, x) in q.iter().enumerate() {
                    let along = dot(*x, [0.0, 0.6, 0.8]);
                    assert!(len(sub(*x, mul([0.0, 0.6, 0.8], along))) < 1e-9 * l, "{i}");
                }
            }
        }
    }

    #[test]
    fn hinges_stay_in_their_limits() {
        let d = std::f64::consts::PI / 180.0;
        let only = |k: usize, lo: f64, hi: f64| {
            let mut l: AxisLimits = [Some((0.0, 0.0)); 3];
            l[k] = Some((lo * d, hi * d));
            Some(l)
        };
        // A robot arm: a turntable, then three hinges.
        let c = chain(
            &[
                [0.0; 3],
                [0.0, 0.5, 0.0],
                [0.0, 1.5, 0.0],
                [0.0, 2.5, 0.0],
                [0.0, 3.0, 0.0],
            ],
            vec![
                only(1, -170.0, 170.0),
                only(0, -100.0, 100.0),
                only(0, 0.0, 150.0),
                only(0, -90.0, 90.0),
            ],
        );
        for t in [
            [1.0, 1.0, 1.0],
            [0.0, 2.0, 0.0],
            [-1.2, 0.4, 0.3],
            [0.2, 1.9, 1.4],
        ] {
            let s = solve(&c, &goal(t));
            let p = c.positions(&s.turn, 1.0);
            assert!(
                len(sub(p[4], t)) <= 1e-7,
                "{t:?}: {:?} {}",
                p[4],
                s.iterations
            );
            let knee = to_euler(&m3_mul(&m3_t(&s.turn[1]), &s.turn[2]));
            assert!(knee[0] > -1e-9 && knee[0] < 150.0 * d + 1e-9);
            assert!(knee[1].abs() < 1e-9 && knee[2].abs() < 1e-9);
        }
        // Out of reach: finite, as close as the straight arm gets.
        let s = solve(&c, &goal([0.0, 0.5, 30.0]));
        let p = c.positions(&s.turn, 1.0);
        assert!((p[4][2] - 2.5).abs() < 1e-3, "{:?}", p[4]);
        // Everything locked: nothing moves.
        let c = chain(&c.p, vec![Some([Some((0.0, 0.0)); 3]); 4]);
        let (p, _) = run(&c, &goal([1.0, 1.0, 1.0]));
        assert!(len(sub(p[4], c.p[4])) < 1e-12);
    }
}
