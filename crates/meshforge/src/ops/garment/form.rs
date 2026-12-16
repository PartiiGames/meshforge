//! The dress form (an abstract mannequin torso: elliptical sections, no
//! head, arms or body detail) and what a garment needs to know about any
//! form it is placed on ([`FormFit`]).

use crate::math::Point3;

/// Height of the built-in form's base above the floor (m).
pub const FORM_BASE: f32 = 0.9;

/// The built-in form's cross-sections, bottom to top: height above the
/// base, half-width (x), half-depth (z). The same numbers as the cloth
/// demo's `web/cloth/garment.js`.
const PROFILE: [[f64; 3]; 14] = [
    [0.0, 0.165, 0.115],
    [0.06, 0.17, 0.118],
    [0.14, 0.155, 0.105],
    [0.22, 0.135, 0.092],
    [0.3, 0.145, 0.098],
    [0.38, 0.16, 0.11],
    [0.44, 0.172, 0.112],
    [0.48, 0.178, 0.105],
    [0.505, 0.17, 0.092],
    [0.525, 0.15, 0.08],
    [0.54, 0.115, 0.07],
    [0.552, 0.08, 0.06],
    [0.565, 0.062, 0.054],
    [0.62, 0.058, 0.05],
];

/// The built-in dress form as triangles (closed, outward facing; Y up,
/// facing +Z, base at [`FORM_BASE`]): rings about every centimetre on a
/// Catmull-Rom interpolation of the profile, `segments` around, capped.
/// The same surface as `dressForm()` in the cloth demo.
pub fn dress_form(segments: u32) -> (Vec<Point3>, Vec<[u32; 3]>) {
    let seg = segments.max(8) as usize;
    let p = |k: isize| PROFILE[k.clamp(0, PROFILE.len() as isize - 1) as usize];
    let cr = |p0: f64, p1: f64, p2: f64, p3: f64, t: f64| {
        0.5 * (2.0 * p1
            + (p2 - p0) * t
            + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t * t
            + (3.0 * p1 - p0 - 3.0 * p2 + p3) * t * t * t)
    };
    let mut rings: Vec<[f64; 3]> = Vec::new();
    for k in 0..PROFILE.len() - 1 {
        let (y0, y1) = (PROFILE[k][0], PROFILE[k + 1][0]);
        let sub = ((y1 - y0) / 0.01).round().max(1.0) as usize;
        for s in 0..sub {
            let t = s as f64 / sub as f64;
            let k = k as isize;
            let v = |c: usize| cr(p(k - 1)[c], p(k)[c], p(k + 1)[c], p(k + 2)[c], t);
            rings.push([v(0), v(1), v(2)]);
        }
    }
    let mut pos: Vec<Point3> = Vec::with_capacity(rings.len() * seg + 2);
    for r in &rings {
        for i in 0..seg {
            let th = i as f64 / seg as f64 * std::f64::consts::TAU;
            pos.push([
                (r[1] * libm::sin(th)) as f32,
                (FORM_BASE as f64 + r[0]) as f32,
                (r[2] * libm::cos(th)) as f32,
            ]);
        }
    }
    let ring = |r: usize, i: usize| (r * seg + i % seg) as u32;
    let mut tris = Vec::new();
    for r in 0..rings.len() - 1 {
        for i in 0..seg {
            let (a, b, c, d) = (
                ring(r, i),
                ring(r, i + 1),
                ring(r + 1, i + 1),
                ring(r + 1, i),
            );
            tris.push([a, b, c]);
            tris.push([a, c, d]);
        }
    }
    let bottom = pos.len() as u32;
    pos.push([0.0, (FORM_BASE as f64 + rings[0][0]) as f32, 0.0]);
    let top = pos.len() as u32;
    pos.push([
        0.0,
        (FORM_BASE as f64 + rings[rings.len() - 1][0]) as f32,
        0.0,
    ]);
    let last = rings.len() - 1;
    for i in 0..seg {
        tris.push([bottom, ring(0, i + 1), ring(0, i)]);
        tris.push([top, ring(last, i), ring(last, i + 1)]);
    }
    (pos, tris)
}

/// How far the built-in form's arm stubs slope down from horizontal
/// (degrees), like a retail mannequin's upper arms.
pub const ARM_ANGLE_DEG: f64 = 25.0;
/// Centre of an arm stub's buried root sphere (x for the +X arm; y above
/// [`FORM_BASE`]): inside the torso, so the stub leaves it just under the
/// shoulder point.
const ARM_ROOT: [f64; 3] = [0.13, 0.465, 0.0];
/// Root to tip centre (m).
const ARM_LENGTH: f64 = 0.2;
/// Radius at the root and at the tip (m); the depth (z) is this fraction.
const ARM_R0: f64 = 0.047;
const ARM_R1: f64 = 0.04;
const ARM_DEPTH: f64 = 0.92;

/// One arm stub of the built-in form, `side` +1 (+X) or -1: a closed,
/// outward-facing tapered capsule from inside the torso out along
/// [`ARM_ANGLE_DEG`] below horizontal, `segments` around. The same surface
/// as `formArms()` in the cloth demo.
pub fn dress_form_arm(side: f64, segments: u32) -> (Vec<Point3>, Vec<[u32; 3]>) {
    let seg = segments.max(6) as usize;
    let side = if side < 0.0 { -1.0 } else { 1.0 };
    let a = ARM_ANGLE_DEG.to_radians();
    let d = [side * libm::cos(a), -libm::sin(a), 0.0];
    let u = [side * libm::sin(a), libm::cos(a), 0.0];
    let root = [
        side * ARM_ROOT[0],
        FORM_BASE as f64 + ARM_ROOT[1],
        ARM_ROOT[2],
    ];
    let tip = [0, 1, 2].map(|k| root[k] + ARM_LENGTH * d[k]);
    // Rings: (centre, radius), root pole to tip pole.
    let mut rings: Vec<([f64; 3], f64)> = Vec::new();
    let caps = 6;
    for i in 1..caps {
        let phi = -std::f64::consts::FRAC_PI_2 * (1.0 - i as f64 / caps as f64);
        rings.push((
            [0, 1, 2].map(|k| root[k] + ARM_R0 * libm::sin(phi) * d[k]),
            ARM_R0 * libm::cos(phi),
        ));
    }
    let n = (ARM_LENGTH / 0.01).round() as usize;
    for i in 0..=n {
        let t = i as f64 / n as f64;
        rings.push((
            [0, 1, 2].map(|k| root[k] + t * ARM_LENGTH * d[k]),
            ARM_R0 + (ARM_R1 - ARM_R0) * t,
        ));
    }
    for i in 1..caps {
        let phi = std::f64::consts::FRAC_PI_2 * i as f64 / caps as f64;
        rings.push((
            [0, 1, 2].map(|k| tip[k] + ARM_R1 * libm::sin(phi) * d[k]),
            ARM_R1 * libm::cos(phi),
        ));
    }
    let mut pos: Vec<Point3> = Vec::new();
    let f = |q: [f64; 3]| [q[0] as f32, q[1] as f32, q[2] as f32];
    pos.push(f([0, 1, 2].map(|k| root[k] - ARM_R0 * d[k])));
    for (c, r) in &rings {
        for i in 0..seg {
            let th = i as f64 / seg as f64 * std::f64::consts::TAU;
            let (ct, st) = (libm::cos(th), libm::sin(th));
            pos.push(f([
                c[0] + r * ct * u[0],
                c[1] + r * ct * u[1],
                c[2] + r * ARM_DEPTH * st,
            ]));
        }
    }
    pos.push(f([0, 1, 2].map(|k| tip[k] + ARM_R1 * d[k])));
    let ring = |r: usize, i: usize| (1 + r * seg + i % seg) as u32;
    let mut tris = Vec::new();
    for i in 0..seg {
        tris.push([0, ring(0, i), ring(0, i + 1)]);
    }
    for r in 0..rings.len() - 1 {
        for i in 0..seg {
            let (a, b, c, e) = (
                ring(r, i),
                ring(r, i + 1),
                ring(r + 1, i + 1),
                ring(r + 1, i),
            );
            tris.push([a, c, b]);
            tris.push([a, e, c]);
        }
    }
    let last = rings.len() - 1;
    let pole = (pos.len() - 1) as u32;
    for i in 0..seg {
        tris.push([pole, ring(last, i + 1), ring(last, i)]);
    }
    // Outward facing whichever way the frame turned (the -X arm mirrors it).
    let vol: f64 = tris
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(|v| pos[v as usize].map(|x| x as f64));
            a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                + a[2] * (b[0] * c[1] - b[1] * c[0])
        })
        .sum();
    if vol < 0.0 {
        for t in tris.iter_mut() {
            t.swap(1, 2);
        }
    }
    (pos, tris)
}

/// The built-in form with both arm stubs: the torso of [`dress_form`]
/// (`segments` around) followed by the +X and the -X arm
/// ([`dress_form_arm`], half as many segments), as one triangle list of
/// three closed shells; the stubs' roots are buried in the torso.
/// [`crate::ops::cloth::ClothCollider::union`] made from the list collides
/// as their union ([`crate::ops::cloth::ClothCollider::from_triangles`]
/// judges points by the armpit against the buried roots too).
/// [`crate::ops::garment::tshirt`] tells the shells apart and hangs the
/// sleeves on the arms.
pub fn dress_form_with_arms(segments: u32) -> (Vec<Point3>, Vec<[u32; 3]>) {
    let (mut pos, mut tris) = dress_form(segments);
    for side in [1.0, -1.0] {
        let (p, t) = dress_form_arm(side, (segments / 2).max(12));
        let base = pos.len() as u32;
        pos.extend(p);
        tris.extend(t.into_iter().map(|t| t.map(|v| v + base)));
    }
    (pos, tris)
}

/// What a garment needs to know about the form it is placed on, measured
/// from its vertices. The form stands Y up, facing +Z, centred on the Y
/// axis (x = z = 0), and is roughly symmetric left to right.
#[derive(Clone, Debug, PartialEq)]
pub struct FormFit {
    /// Front-view silhouette of the top: `(x, y)` with `y` the highest
    /// point of the form at half-width `x` or wider, for `x` in steps of
    /// 5 mm from 0 to the form's widest half-width. Never increases.
    pub silhouette: Vec<(f32, f32)>,
    /// Widest half-width (x) of the torso below the shoulders.
    pub half_width: f32,
    /// Deepest half-depth (z) of the torso below the shoulders.
    pub half_depth: f32,
    /// Lowest point of the form.
    pub bottom: f32,
    /// Highest point of the form (top of the neck).
    pub top: f32,
}

impl FormFit {
    /// Measures a form from its vertices; `None` for fewer than 4 points or
    /// a degenerate (flat) form.
    pub fn measure(positions: &[Point3]) -> Option<FormFit> {
        if positions.len() < 4 || positions.iter().any(|p| p.iter().any(|c| !c.is_finite())) {
            return None;
        }
        let max_x = positions.iter().map(|p| p[0].abs()).fold(0.0f32, f32::max);
        let bottom = positions.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min);
        let top = positions
            .iter()
            .map(|p| p[1])
            .fold(f32::NEG_INFINITY, f32::max);
        if !(max_x > 0.0 && top > bottom) {
            return None;
        }
        let step = 0.005f32;
        let n = (max_x / step).ceil() as usize + 1;
        // Highest y per bin of |x|, then a running max from the outside in.
        let mut bin = vec![f32::NEG_INFINITY; n + 1];
        for p in positions {
            let b = ((p[0].abs() / step) as usize).min(n);
            bin[b] = bin[b].max(p[1]);
        }
        let mut sil = vec![(0.0f32, 0.0f32); n + 1];
        let mut run = f32::NEG_INFINITY;
        for b in (0..=n).rev() {
            run = run.max(bin[b]);
            sil[b] = (b as f32 * step, if run.is_finite() { run } else { bottom });
        }
        // Torso size: below a line 6 cm under the shoulders' highest point
        // past the neck (the silhouette where it stops being the neck).
        // Only bins the form reaches: past its widest point the silhouette
        // is the floor, which is not a shoulder (a box-shaped form has a
        // flat top and no drop at all: its shoulders are its top).
        let neck_y = top;
        let last = bin.iter().rposition(|y| y.is_finite()).unwrap_or(0);
        let shoulder_y = sil[..=last]
            .iter()
            .find(|&&(_, y)| y < neck_y - 0.02)
            .map(|&(_, y)| y)
            .unwrap_or(top);
        let below = shoulder_y - 0.06;
        let mut hw = 0.0f32;
        let mut hd = 0.0f32;
        for p in positions.iter().filter(|p| p[1] < below) {
            hw = hw.max(p[0].abs());
            hd = hd.max(p[2].abs());
        }
        if !(hw > 0.0 && hd > 0.0) {
            return None;
        }
        Some(FormFit {
            silhouette: sil,
            half_width: hw,
            half_depth: hd,
            bottom,
            top,
        })
    }

    /// The silhouette height at half-width `x` (linear between samples;
    /// beyond the form, its last height).
    pub fn height_at(&self, x: f32) -> f32 {
        let x = x.abs();
        let s = &self.silhouette;
        let step = if s.len() > 1 { s[1].0 - s[0].0 } else { 1.0 };
        let f = x / step;
        let i = f.floor() as usize;
        if i + 1 >= s.len() {
            return s[s.len() - 1].1;
        }
        let t = f - i as f32;
        s[i].1 + (s[i + 1].1 - s[i].1) * t
    }
}

/// Front and back depth of a form seen along Z: for a grid over x and y
/// (5 mm), the largest z (front) and the smallest z (back) of the form's
/// surface there; `NAN` where the form is not.
#[derive(Clone, Debug)]
pub(crate) struct DepthMap {
    x0: f32,
    y0: f32,
    step: f32,
    nx: usize,
    ny: usize,
    front: Vec<f32>,
    back: Vec<f32>,
}

impl DepthMap {
    pub(crate) fn new(pos: &[Point3], tris: &[[u32; 3]]) -> DepthMap {
        let (mut lo, mut hi) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
        for p in pos {
            for k in 0..2 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        // 5 mm cells, coarser for a form over 2.5 m, so the grid stays at
        // most 513 x 513 (2 MB) whatever the form's size.
        let step = 0.005f32.max((hi[0] - lo[0]).max(hi[1] - lo[1]) / 512.0);
        let nx = (((hi[0] - lo[0]) / step).ceil() as usize + 1).min(513);
        let ny = (((hi[1] - lo[1]) / step).ceil() as usize + 1).min(513);
        let mut front = vec![f32::NAN; nx * ny];
        let mut back = vec![f32::NAN; nx * ny];
        for t in tris {
            let [a, b, c] = t.map(|i| pos[i as usize]);
            let d = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            if d.abs() < 1e-12 {
                continue;
            }
            let gx = |v: f32| ((v - lo[0]) / step).floor().max(0.0) as usize;
            let gy = |v: f32| ((v - lo[1]) / step).floor().max(0.0) as usize;
            let (i0, i1) = (
                gx(a[0].min(b[0]).min(c[0])),
                (gx(a[0].max(b[0]).max(c[0])) + 1).min(nx - 1),
            );
            let (j0, j1) = (
                gy(a[1].min(b[1]).min(c[1])),
                (gy(a[1].max(b[1]).max(c[1])) + 1).min(ny - 1),
            );
            for j in j0..=j1 {
                for i in i0..=i1 {
                    let (px, py) = (lo[0] + i as f32 * step, lo[1] + j as f32 * step);
                    let w1 = ((px - a[0]) * (c[1] - a[1]) - (py - a[1]) * (c[0] - a[0])) / d;
                    let w2 = ((b[0] - a[0]) * (py - a[1]) - (b[1] - a[1]) * (px - a[0])) / d;
                    let w0 = 1.0 - w1 - w2;
                    let e = -1e-4;
                    if w0 < e || w1 < e || w2 < e {
                        continue;
                    }
                    let z = w0 * a[2] + w1 * b[2] + w2 * c[2];
                    let k = j * nx + i;
                    if front[k].is_nan() || front[k] < z {
                        front[k] = z;
                    }
                    if back[k].is_nan() || back[k] > z {
                        back[k] = z;
                    }
                }
            }
        }
        DepthMap {
            x0: lo[0],
            y0: lo[1],
            step,
            nx,
            ny,
            front,
            back,
        }
    }

    /// The form's half-width (largest |x|) and half-depth (largest |z|) in
    /// the grid row nearest height `y`; `None` where the form is not.
    pub(crate) fn section(&self, y: f32) -> Option<(f32, f32)> {
        let fj = ((y - self.y0) / self.step).round();
        if !(fj >= 0.0 && (fj as usize) < self.ny) {
            return None;
        }
        let j = fj as usize;
        let (mut hw, mut hd) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
        for i in 0..self.nx {
            let k = j * self.nx + i;
            if self.front[k].is_finite() {
                hw = hw.max((self.x0 + i as f32 * self.step).abs());
                hd = hd.max(self.front[k].abs()).max(self.back[k].abs());
            }
        }
        (hw.is_finite()).then_some((hw, hd))
    }

    /// The form's surface depth at (x, y) on the front (`back`: the back,
    /// as a positive distance behind z = 0); `NEG_INFINITY` off the form.
    pub(crate) fn depth(&self, x: f32, y: f32, back: bool) -> f32 {
        let fi = (x - self.x0) / self.step;
        let fj = (y - self.y0) / self.step;
        if !(fi >= 0.0 && fj >= 0.0) {
            return f32::NEG_INFINITY;
        }
        let (i, j) = (fi.round() as usize, fj.round() as usize);
        let mut best = f32::NEG_INFINITY;
        // Nearest cell and its neighbours (a conservative lookup).
        for jj in j.saturating_sub(1)..=(j + 1).min(self.ny - 1) {
            for ii in i.saturating_sub(1)..=(i + 1).min(self.nx - 1) {
                let k = jj * self.nx + ii;
                let v = if back { -self.back[k] } else { self.front[k] };
                if v > best {
                    best = v;
                }
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arm_stubs_are_closed_outward_shells() {
        for side in [1.0, -1.0] {
            let (p, t) = dress_form_arm(side, 24);
            let (open, nonman) = crate::ops::garment::edge_report(&t);
            assert_eq!((open, nonman), (0, 0));
            let vol: f64 = t
                .iter()
                .map(|t| {
                    let [a, b, c] = t.map(|v| p[v as usize].map(|x| x as f64));
                    (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                        + a[2] * (b[0] * c[1] - b[1] * c[0]))
                        / 6.0
                })
                .sum();
            // A tapered capsule: about pi r^2 L plus the end spheres.
            assert!(vol > 1.0e-3 && vol < 2.0e-3, "{vol}");
            // It leaves the torso just under the shoulder and ends near
            // where a T-shirt sleeve does.
            let max_x = p
                .iter()
                .map(|q| q[0] * side as f32)
                .fold(f32::MIN, f32::max);
            assert!((0.33..0.37).contains(&max_x), "{max_x}");
        }
        let (p, t) = dress_form_with_arms(48);
        assert_eq!(
            p.len(),
            dress_form(48).0.len() + 2 * dress_form_arm(1.0, 24).0.len()
        );
        assert_eq!(crate::ops::garment::edge_report(&t), (0, 0));
    }

    #[test]
    fn the_form_with_arms_is_one_sound_collider() {
        use crate::ops::cloth::ClothCollider;
        let (p, t) = dress_form_with_arms(48);
        let torso = ClothCollider::from_triangles(dress_form(48).0, dress_form(48).1).unwrap();
        let all = ClothCollider::union(p.clone(), t.clone()).unwrap();
        assert!(all.is_closed());
        // Points inside the torso near the armpit, just under where the
        // stubs leave it, read as inside the whole form.
        let base = FORM_BASE;
        for side in [1.0f32, -1.0] {
            for (x, y, z) in [
                (0.12, 0.43, 0.0),
                (0.135, 0.40, 0.02),
                (0.125, 0.45, -0.03),
                (0.14, 0.38, 0.0),
            ] {
                let q = [side * x, base + y, z];
                let h = torso.query(q, 0.3).unwrap();
                assert!(h.signed_distance < 0.0, "not inside the torso: {q:?}");
                let h = all.query(q, 0.3).unwrap();
                assert!(
                    h.signed_distance < 0.0,
                    "inside the torso but outside the form: {q:?} {}",
                    h.signed_distance
                );
            }
        }
        // The plain collider judges some of them against an arm's buried
        // root, which says outside.
        let plain = ClothCollider::from_triangles(p.clone(), t.clone()).unwrap();
        assert!([1.0f32, -1.0].iter().any(|s| {
            plain.query([s * 0.135, base + 0.40, 0.02], 0.3).unwrap().signed_distance > 0.0
        }));
        // And the arms are solid: a point on an arm's axis is inside.
        for side in [1.0f32, -1.0] {
            let a = (ARM_ANGLE_DEG as f32).to_radians();
            let q = [
                side * (0.13 + 0.12 * a.cos()),
                base + 0.465 - 0.12 * a.sin(),
                0.0,
            ];
            assert!(all.query(q, 0.3).unwrap().signed_distance < 0.0, "{q:?}");
        }
    }

    #[test]
    fn built_in_form_measures_like_its_profile() {
        let (pos, tris) = dress_form(48);
        assert_eq!(tris.len(), pos.len() * 2 - 4);
        let fit = FormFit::measure(&pos).unwrap();
        assert!((fit.half_width - 0.178).abs() < 0.003, "{}", fit.half_width);
        assert!((fit.half_depth - 0.118).abs() < 0.003, "{}", fit.half_depth);
        assert!(
            fit.top > FORM_BASE + 0.6 && fit.top < FORM_BASE + 0.62,
            "{}",
            fit.top
        );
        // The shoulder is lower than the neck and falls outwards.
        assert!(fit.height_at(0.1) < fit.top - 0.01);
        assert!(fit.height_at(0.15) < fit.height_at(0.1));
    }
}
