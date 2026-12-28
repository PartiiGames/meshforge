//! Coat: the colour of a point of the skin or the eye, and its bake into
//! the one texture.

use super::coat2;
use super::face;
use super::field::{map_n, Field};
use super::layout::{Foot, Layout};
use super::spec::{AnimalSpec, CoatPattern, EarShape, Species};
use crate::math::{add, cross, dot, normalize, scale, sub, Vec3};

pub(super) type Rgb = [f32; 3];

fn hash3(x: i32, y: i32, z: i32, seed: u32) -> f32 {
    let mut h = (x as u32)
        .wrapping_mul(0x8da6_b343)
        .wrapping_add((y as u32).wrapping_mul(0xd816_3841))
        .wrapping_add((z as u32).wrapping_mul(0xcb1a_b31f))
        .wrapping_add(seed.wrapping_mul(0x9e37_79b9));
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297a_2d39);
    h ^= h >> 15;
    (h >> 8) as f32 / 16_777_216.0
}

/// Value noise, 0..1.
pub(super) fn noise(p: Vec3, seed: u32) -> f32 {
    let f = p.map(f32::floor);
    let t = [0, 1, 2].map(|i| {
        let u = p[i] - f[i];
        u * u * (3.0 - 2.0 * u)
    });
    let i = f.map(|x| x as i32);
    let mut v = 0.0;
    for c in 0..8 {
        let o = [c & 1, c >> 1 & 1, c >> 2];
        let w = (0..3).fold(1.0, |w, k| w * if o[k] == 1 { t[k] } else { 1.0 - t[k] });
        v += w * hash3(i[0] + o[0], i[1] + o[1], i[2] + o[2], seed);
    }
    v
}

pub(super) fn step(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(super) fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

fn rgb(c: [u8; 3]) -> Rgb {
    c.map(|x| x as f32 / 255.0)
}

/// Patchy noise, 0..1.
pub(super) fn patches(p: Vec3, seed: u32) -> f32 {
    noise(scale(p, 3.6), seed ^ 5) * 0.75 + noise(scale(p, 9.0), seed ^ 6) * 0.25
}

/// 1 on small round spots.
pub(super) fn spots(p: Vec3, seed: u32) -> f32 {
    let g = scale(p, 11.0);
    let f = g.map(|x| x.floor() as i32);
    let mut m = 0.0f32;
    for i in 0..27 {
        let k = [f[0] + i % 3 - 1, f[1] + i / 3 % 3 - 1, f[2] + i / 9 - 1];
        let r = |s: u32| hash3(k[0], k[1], k[2], seed ^ s);
        let o = [k[0] as f32 + r(1), k[1] as f32 + r(2), k[2] as f32 + r(3)];
        let d = sub(g, o);
        let rad = 0.22 + 0.24 * r(4);
        m = m.max(step(rad, rad * 0.8, dot(d, d).sqrt()));
    }
    m
}

/// The pale second colour of version 2.
pub(super) const PALE: Rgb = [240.0 / 255.0, 228.0 / 255.0, 208.0 / 255.0];

/// Colours resolved from the spec.
pub(super) struct Coat {
    pub c1: Rgb,
    pub c2: Rgb,
    pub eye: Rgb,
    hair: Rgb,
    pub nose: Rgb,
    pub pattern: CoatPattern,
    pub amount: f32,
    pub seed: u32,
}

pub(super) fn coat(spec: &AnimalSpec) -> Coat {
    let (c1, c2, eye, pattern) = match spec.species {
        Species::Dog => ([0xc4, 0x86, 0x45], [0xf6, 0xe6, 0xcc], [0x8e, 0x56, 0x28], CoatPattern::Belly),
        Species::Cat => ([0xd9, 0x8b, 0x43], [0xa4, 0x55, 0x1f], [0x7f, 0xa8, 0x3c], CoatPattern::Stripes),
        Species::Fox => ([0xd8, 0x69, 0x25], [0xfa, 0xf0, 0xe2], [0xb8, 0x74, 0x22], CoatPattern::Belly),
        Species::Horse => ([0x8a, 0x4f, 0x2a], [0xf2, 0xea, 0xdf], [0x3a, 0x22, 0x14], CoatPattern::Socks),
    };
    let pattern = spec.pattern.unwrap_or(pattern);
    let c1 = rgb(spec.coat.unwrap_or(c1));
    let mut c2 = rgb(c2);
    if !spec.is_old() {
        // Dark markings on the main colour, or pale parts beside it.
        c2 = match pattern {
            CoatPattern::Stripes | CoatPattern::Saddle | CoatPattern::Spots => [c1[0] * 0.55, c1[1] * 0.46, c1[2] * 0.42],
            _ => PALE,
        };
    }
    let hair = scale(c1, 0.30);
    Coat {
        c1,
        c2: spec.coat2.map_or(c2, rgb),
        eye: rgb(spec.eye_color.unwrap_or(eye)),
        hair,
        nose: match spec.species {
            Species::Cat => [0.72, 0.42, 0.40],
            _ => [0.12, 0.10, 0.10],
        },
        pattern,
        amount: spec.pattern_amount,
        seed: spec.seed,
    }
}

/// Colour of the eyeball at `p` (body units).
pub(super) fn eye_color(l: &Layout, c: &Coat, p: Vec3) -> Rgb {
    let sx = if p[0] < 0.0 { -1.0 } else { 1.0 };
    let (o, r, g) = l.eye;
    let (o, g) = ([o[0] * sx, o[1], o[2]], [g[0] * sx, g[1], g[2]]);
    // The eyes look ahead, more than the sockets do.
    let g = if l.old { g } else { normalize(add(scale(g, 0.45), scale(l.head.z, 0.55))) };
    let v = scale(sub(p, o), 1.0 / r);
    let gx = normalize(cross([0.0, 1.0, 0.0], g));
    let gy = cross(g, gx);
    let (x, y, z) = (dot(v, gx), dot(v, gy), dot(v, g));
    if let (false, Some(f)) = (l.old, &l.face) {
        return coat2::eye_color(c, l.species == Species::Cat, f.t.iris, x, y, z > 0.0);
    }
    let rad = (x * x + y * y).sqrt() + if z < 0.0 { 1.0 } else { 0.0 };
    let pupil = match l.species {
        Species::Cat => ((x / 0.20) * (x / 0.20) + (y / 0.60) * (y / 0.60)).sqrt(),
        Species::Horse => ((x / 0.60) * (x / 0.60) + (y / 0.38) * (y / 0.38)).sqrt(),
        _ => rad / l.face.as_ref().map_or(0.50, |f| f.t.iris[1]),
    };
    let iris_r = match &l.face {
        Some(f) => f.t.iris[0],
        None if l.species == Species::Cat => 0.92,
        None => 0.84,
    };
    // Lighter towards the bottom of the iris, as light falls through it.
    let iris = scale(c.eye, 0.95 + 0.65 * step(0.5, -0.8, y));
    let mut k = mix(iris, scale(c.eye, 0.25), step(iris_r - 0.20, iris_r, rad));
    k = mix(k, [0.93, 0.90, 0.86], step(iris_r, iris_r + 0.05, rad));
    k = mix([0.0; 3], k, step(0.92, 1.08, pupil));
    let spot = |cx: f32, cy: f32, rr: f32| {
        let d = ((x - cx) * (x - cx) + (y - cy) * (y - cy)).sqrt();
        step(rr, rr * 0.75, d)
    };
    k = mix(k, [1.0; 3], spot(0.26, 0.34, 0.19).max(0.55 * spot(-0.28, -0.32, 0.10)));
    k
}

/// Colour of the skin of version 1 at `p` with normal `n` and openness `ao` (0..1).
pub(super) fn skin_color(l: &Layout, c: &Coat, p: Vec3, n: Vec3, ao: f32) -> Rgb {
    let seed = c.seed;
    let sx = if p[0] < 0.0 { -1.0f32 } else { 1.0 };
    let h = l.head.to_head(p);
    let hn = [n[0], dot(n, l.head.y), dot(n, l.head.z)];
    let neck_joint_z = -0.02;
    let on_head = step(neck_joint_z - 0.05, neck_joint_z + 0.05, h[2]) * step(0.42, 0.30, h[1].abs());
    let prim = |i: usize| l.field.prims[i].eval(p);
    let near_head = h[2] > -0.25 && h[1].abs() < 0.5;

    // Hair direction: back along the body, down the legs, back over the head.
    let leg = step(l.elbow_y + 0.10, l.elbow_y - 0.05, p[1]);
    let back = normalize([0.0, -0.30, -1.0]);
    let flow = if near_head && on_head > 0.5 {
        scale(l.head.z, -1.0)
    } else {
        normalize(add(scale(back, 1.0 - leg), scale([0.0, -1.0, 0.0], leg)))
    };
    let along = dot(p, flow);
    let q = sub(p, scale(flow, along * 0.88));
    let fine = noise(scale(q, 120.0), 11) * 0.6 + noise(scale(q, 55.0), 12) * 0.4;
    let soft = noise(scale(p, 7.0), 13);

    let (lo, hi) = (l.mid[0], l.mid[1]);
    let t = (p[1] - lo) / (hi - lo);
    // Uneven borders that follow the hair.
    let wob = noise(scale(p, 9.0), seed ^ 21) - 0.5 + 0.7 * (noise(scale(q, 60.0), seed ^ 22) - 0.5);
    let torso = 1.0 - on_head;
    let tail_d = if p[2] < l.tail[0][2] + 0.05 {
        (l.parts.tail.0..l.parts.tail.1).map(prim).fold(f32::MAX, f32::min)
    } else {
        1.0
    };
    let on_tail = step(0.03, 0.0, tail_d) * step(l.tail[0][2] + 0.01, l.tail[0][2] - 0.04, p[2]);
    let tail_f = if on_tail > 0.0 {
        // Share of the way along the tail.
        let (mut best, mut at) = (f32::MAX, 0.0);
        for (i, s) in l.tail.iter().enumerate() {
            let d = sub(p, *s);
            let d = dot(d, d);
            if d < best {
                best = d;
                at = i as f32 / (l.tail.len() - 1) as f32;
            }
        }
        at
    } else {
        0.0
    };

    // The second colour.
    let muzzle = step(l.muzzle[0] - 0.02, l.muzzle[0] + 0.06, h[2]) * on_head;
    let low_face = step(0.030, -0.012, h[1] + 0.05 * wob) * step(0.02, 0.08, h[2]) * on_head;
    let front = if l.species == Species::Dog {
        // A bib with a clear edge, none of it on the legs.
        step(0.44, 0.54, n[2] + 0.13 * wob) * step(1.6, 1.4, t) * torso.max(step(-0.05, -0.09, h[1])) * step(0.25, 0.30, p[2]) * step(l.elbow_y - 0.01, l.elbow_y + 0.02, p[1] + 0.05 * wob)
    } else {
        step(0.25, 0.75, n[2]) * step(0.95, 0.55, t) * torso * step(0.30, 0.42, p[2])
    };
    let m = match c.pattern {
        CoatPattern::Solid => 0.0,
        CoatPattern::Belly => {
            let dog = l.species == Species::Dog;
            let under = if dog { step(-0.45, -0.62, n[1] + 0.15 * wob) } else { step(0.35, -0.15, n[1]) };
            let belly = step(0.30, 0.10, t + 0.22 * wob) * under * torso * (1.0 - leg);
            let inside = step(-0.2, -0.8, n[0] * sx) * step(l.elbow_y + 0.18, l.elbow_y, p[1]) * 0.45;
            let paws = if dog {
                step(l.wrist_y * 0.80 + 0.006, l.wrist_y * 0.80 - 0.006, p[1] + 0.05 * wob)
            } else {
                step(l.wrist_y * 0.62, l.wrist_y * 0.42, p[1] + 0.05 * wob)
            };
            let tip = if l.species == Species::Fox {
                step(0.66, 0.74, tail_f + 0.12 * wob)
            } else {
                0.7 * step(0.2, -0.5, n[1]) * step(0.15, 0.4, tail_f)
            } * on_tail;
            let blaze = step(0.0225, 0.0175, h[0].abs() + 0.004 * wob) * step(0.05, 0.12, h[1] - 0.2 * h[2] + 0.06) * step(0.05, 0.13, h[2]) * on_head;
            let paws = if l.species == Species::Fox { 0.0 } else { paws };
            let inside = if l.species == Species::Fox || dog { 0.0 } else { inside };
            let blaze = if dog { blaze } else { 0.0 };
            let snout = if dog { muzzle * step(0.075, 0.045, h[1]) } else { 0.0 };
            let throat = step(0.1, -0.5, n[1]) * step(0.2, 0.35, p[2]) * step(l.elbow_y, l.elbow_y + 0.08, p[1]);
            // Not on the outside of the legs, where it reads as a smudge.
            let on_limb = l.parts.limbs.iter().chain(&l.parts.masses).map(|&i| prim(i)).fold(f32::MAX, f32::min);
            let belly = belly * (1.0 - step(0.10, 0.45, n[0] * sx) * step(0.05, 0.02, on_limb));
            belly.max(inside).max(paws).max(tip).max(blaze).max(low_face).max(front).max(snout).max(throat)
        }
        CoatPattern::Saddle => {
            let back = step(0.42, 0.60, t + 0.35 * wob) * (1.0 - leg) * torso;
            back.max(on_tail * step(-0.6, 0.1, n[1])).max(0.8 * step(0.06, 0.10, h[1]) * on_head * step(0.12, 0.05, h[2]))
        }
        CoatPattern::Patches => {
            let v = patches(p, seed);
            // The face gets a mask with a blaze, not a patch edge.
            let snout = muzzle * step(0.050, 0.020, h[1]);
            let half = 0.015 + 0.010 * step(0.0, 0.10, h[1]);
            let mask = step(half + 0.012, half - 0.012, h[0].abs() + 0.02 * wob).max(snout).max(low_face);
            let v = v + 0.05 * wob + (0.35 + 0.35 * mask - v) * on_head;
            step(0.505, 0.555, v)
        }
        CoatPattern::Spots => spots(p, seed) * (1.0 - 0.8 * muzzle),
        CoatPattern::Stripes => {
            let warp = 0.55 * (noise(scale(p, 5.0), seed ^ 7) - 0.5);
            let tri = |x: f32| ((x - x.floor()) * 2.0 - 1.0).abs();
            let bands = |x: f32, w: f32| step(w, w + 0.16, tri(x + warp));
            let flank = bands(p[2] * 8.5 + 0.35 * p[1], 0.50) * step(0.18, 0.45, t) * (1.0 - leg) * torso * (1.0 - on_tail);
            let legs = bands(p[1] * 10.0, 0.56) * leg * step(0.3, -0.1, -n[0] * sx) * 0.85;
            let tail = bands(tail_f * 7.0 + 0.3, 0.45) * on_tail;
            let brow = step(0.075, 0.10, h[1]) * step(0.20, 0.14, h[2]) * on_head;
            let head = step(0.45, 0.65, tri(h[0] * 17.0 + 0.5 + 0.3 * warp)) * brow;
            let cheek = bands(h[1] * 14.0 + h[2] * 4.0, 0.62) * step(0.085, 0.12, h[0].abs()) * step(0.02, 0.08, h[2]) * on_head * step(0.10, 0.06, h[1]);
            flank.max(legs).max(tail).max(head).max(cheek)
        }
        CoatPattern::Socks => {
            let top = if p[2] > 0.0 { l.wrist_y } else { l.ankle_y } * 0.80;
            let sock = step(top + 0.012, top - 0.012, p[1] + 0.05 * wob);
            let blaze = step(0.021, 0.013, h[0].abs() + 0.010 * wob) * step(0.0, 0.03, h[1] - 0.012 + 0.03 * h[2]) * step(0.08, 0.12, h[2]) * on_head;
            sock.max(blaze)
        }
    };
    // Hanging ears keep the main colour.
    let floppy = near_head && l.ear_shape == EarShape::Floppy && c.pattern != CoatPattern::Spots;
    let m = if floppy { m * step(0.002, 0.008, prim(l.parts.ear)) } else { m };
    let mut k = mix(c.c1, c.c2, m * c.amount);
    // Cats of any pattern are paler around the mouth and on the chest.
    if l.species == Species::Cat && c.pattern == CoatPattern::Stripes {
        let pale = mix(c.c1, [1.0, 0.95, 0.88], 0.72);
        let b = step(0.22, 0.05, t) * step(0.2, -0.3, n[1]) * torso * (1.0 - leg);
        let chin = step(0.030, 0.012, h[1] + 0.25 * h[0].abs()) * step(0.15, 0.20, h[2]) * on_head;
        let paws = step(l.wrist_y * 0.60, l.wrist_y * 0.45, p[1]);
        k = mix(k, pale, b.max(chin).max(0.7 * front).max(paws));
    }
    let dark = [0.14, 0.10, 0.09];
    if l.species == Species::Fox {
        let sock = step(l.elbow_y * 0.80, l.elbow_y * 0.55, p[1] + 0.04 * wob);
        k = mix(k, dark, sock);
    }

    // Darker along the back, lighter below.
    let back = if l.species == Species::Dog { 0.86 } else { 0.94 };
    k = scale(k, back + (1.04 - back) * step(0.95, 0.25, t).max(leg) * torso + (0.99 - back) * on_head);

    // Mane and hair tail.
    let mut strand = 0.22;
    if let Some(mane) = l.parts.mane {
        let d = (mane.0..mane.1).map(prim).fold(f32::MAX, f32::min);
        let others = if tail_d < 0.02 && l.tail[0][2] - 0.01 > p[2] { 1.0 } else { step(0.006, 0.001, d) };
        // Streaks down the length of the hair.
        let down = [p[0] * 60.0, p[1] * 7.0, p[2] * 60.0];
        let streak = noise(down, seed ^ 31) * 0.6 + noise(scale(down, 2.3), seed ^ 32) * 0.4;
        k = mix(k, scale(c.hair, 0.55 + 1.1 * streak), others);
        strand *= 1.0 - 0.5 * others;
    }
    // Hooves.
    if l.foot == Foot::Hoof {
        let top = 0.060;
        let hoof = step(top + 0.004, top - 0.002, p[1]);
        k = mix(k, scale([0.23, 0.18, 0.15], 0.8 + 0.4 * p[1] / top), hoof);
        strand *= 1.0 - hoof;
    } else if p[1] < 0.055 {
        // Lines between the toes.
        let (mut d1, mut d2) = (f32::MAX, f32::MAX);
        for base in [l.parts.feet.0, l.parts.feet.0 + 5] {
            for i in 1..5 {
                let d = prim(base + i);
                if d < d1 {
                    d2 = d1;
                    d1 = d;
                } else if d < d2 {
                    d2 = d;
                }
            }
        }
        let gap = step(0.0045, 0.0015, d2 - d1) * step(0.012, 0.004, d1) * step(-0.1, 0.4, n[2]);
        k = scale(k, 1.0 - 0.55 * gap);
    }

    if near_head {
        // Inside of the ears.
        let ear = prim(l.parts.ear);
        if ear < 0.006 {
            let on = step(0.006, 0.002, ear);
            if l.ear_shape == EarShape::Floppy {
                k = scale(k, 1.0 - 0.28 * on);
            } else {
                let open = dot(hn, normalize([0.42 * sx, 0.0, 0.90]));
                let inner = step(0.55, 0.88, open) * on;
                let pink = if l.species == Species::Fox {
                    mix(c.c2, [0.80, 0.55, 0.48], 0.25)
                } else {
                    mix([0.80, 0.55, 0.48], scale(c.c1, 0.9), 0.35)
                };
                k = mix(k, pink, inner * 0.85);
                strand *= 1.0 - 0.8 * inner;
                if l.species == Species::Fox {
                    k = mix(k, dark, step(0.0, -0.4, open) * on * 0.9);
                }
            }
        }
        // Mouth line, where the lower jaw meets the muzzle.
        let fz = (h[2] - l.muzzle[0]) / (l.muzzle[1] - l.muzzle[0]);
        if fz > -0.4 && h[1] < 0.06 {
            let (a, b) = (prim(l.parts.muzzle), prim(l.parts.muzzle - 1));
            let w = 0.0050;
            let line = if let Some(f) = &l.face {
                // One curve, thinner towards the corner.
                let (d, t) = face::along(&f.mouth, p);
                let w = l.head.s * (0.0033 - 0.0014 * t);
                step(w * 1.25, w * 0.75, d)
            } else {
                step(w, w * 0.4, (a - b).abs()) * step(-0.05, 0.12, fz) * step(0.030, 0.015, a.min(b))
            };
            if l.species == Species::Cat {
                // Two small curves under the nose, ends up.
                let x = h[0].abs();
                let nose = l.head.to_head(l.field.prims[l.parts.nose].center());
                let y0 = nose[1] - 0.030;
                let u = (x - 0.017) / 0.017;
                let y = y0 - 0.007 * (1.0 - u * u);
                let mouth = step(0.0032, 0.0014, (h[1] - y).abs()) * step(0.040, 0.034, x);
                let split = step(0.0030, 0.0014, x) * step(y0 - 0.002, y0 + 0.001, h[1]) * step(nose[1], nose[1] - 0.004, h[1]);
                k = mix(k, scale(dark, 0.9), mouth.max(split) * 0.85 * step(0.10, 0.18, h[2]));
            } else {
                k = mix(k, scale(dark, 0.75), line * 0.9);
            }
            if matches!(l.species, Species::Dog | Species::Fox) {
                let split = step(0.0040, 0.0020, h[0].abs()) * step(0.85, 0.95, fz) * match &l.face {
                    Some(f) => step(0.0, -0.010, h[1]) * step(-0.002, 0.002, p[1] - f.mouth[0][1]),
                    None => step(0.05, 0.02, h[1]) * step(-0.050, -0.045, h[1]),
                };
                k = mix(k, scale(dark, 0.75), split * 0.8);
            }
        }
        // Nose leather and nostrils.
        if l.foot == Foot::Paw {
            let d = prim(l.parts.nose);
            let on = step(0.0045, 0.0015, d);
            let nz = [if l.face.is_some() { 0.0165 } else { 0.012 } * sx, 0.0];
            let nc = l.field.prims[l.parts.nose].center();
            let r = sub(h, l.head.to_head(nc));
            let e = ((r[0] - nz[0]) / 0.0060, (r[1] - nz[1] + 0.003) / 0.0050);
            let hole = step(1.2, 0.7, (e.0 * e.0 + e.1 * e.1).sqrt()) * step(0.0, 0.006, r[2]);
            let shine = step(0.2, 0.9, hn[1]) * 0.16;
            let leather = add(c.nose, [shine; 3]);
            k = mix(k, mix(leather, [0.02; 3], hole), on);
            strand *= 1.0 - on;
        } else {
            // A soft grey muzzle and side nostrils.
            let grey = step(0.72, 1.0, fz) * on_head;
            k = mix(k, [0.24, 0.19, 0.18], grey * 0.75);
            let e = ((h[2] - l.muzzle[1] + 0.012) / 0.013, (h[1] - 0.008) / 0.009);
            let hole = step(1.15, 0.7, (e.0 * e.0 + e.1 * e.1).sqrt()) * step(0.012, 0.022, h[0].abs());
            k = mix(k, [0.05, 0.035, 0.035], hole);
        }
        // Lids.
        let (o, r, _) = l.eye;
        let d = sub(p, [o[0] * sx, o[1], o[2]]);
        let d = dot(d, d).sqrt() / r;
        if l.face.is_none() {
            k = mix(k, scale(dark, 0.6), step(1.38, 1.14, d) * 0.92);
        }
        if l.species == Species::Cat && matches!(c.pattern, CoatPattern::Belly | CoatPattern::Stripes) {
            // A pale dab over each eye lifts the look.
            let b = sub(h, add(l.head.to_head([o[0] * sx, o[1], o[2]]), [-0.010 * sx, 0.046, 0.0]));
            let b = ((b[0] / 0.020) * (b[0] / 0.020) + (b[1] / 0.012) * (b[1] / 0.012)).sqrt();
            k = mix(k, mix(c.c1, [1.0, 0.95, 0.86], 0.45), step(1.0, 0.2, b) * 0.35 * on_head);
        }
    }

    let shade = 0.55 + 0.45 * ao;
    let tone = (1.0 + strand * (fine - 0.5) + 0.10 * (soft - 0.5)) * shade;
    k.map(|x| (x * tone).clamp(0.0, 1.0))
}

/// How open the surface is at `p`: 1 in the open, less in folds.
pub(super) fn openness(f: &Field, p: Vec3, n: Vec3) -> f32 {
    let mut occ = 0.0;
    let mut w = 1.0;
    for i in 1..=5 {
        let d = 0.018 * i as f32;
        occ += w * (d - f.eval(add(p, scale(n, d))).max(0.0)).max(0.0) / d;
        w *= 0.72;
    }
    (1.0 - occ * 0.42).clamp(0.0, 1.0)
}

/// One corner of a triangle to bake.
#[derive(Clone, Copy, Default)]
pub(super) struct BakeCorner {
    pub uv: [f32; 2],
    pub p: Vec3,
    pub n: Vec3,
    pub ao: f32,
    /// On a lid: how far past its dark edge.
    pub rim: f32,
}

/// Bakes `tris` (skin first, then the eyes in `eyes`, then lids) into a `size` square
/// 8-bit sRGB image.
pub(super) fn bake(l: &Layout, c: &Coat, tris: &[[BakeCorner; 3]], eyes: std::ops::Range<usize>, size: usize) -> Vec<u8> {
    // Which triangle owns each texel: centre sampling, first wins.
    let mut owner = vec![u32::MAX; size * size];
    for (ti, t) in tris.iter().enumerate() {
        let q = t.map(|k| [k.uv[0] * size as f32 - 0.5, k.uv[1] * size as f32 - 0.5]);
        let lo = |i: usize| (q[0][i].min(q[1][i]).min(q[2][i]).ceil().max(0.0)) as usize;
        let hi = |i: usize| (q[0][i].max(q[1][i]).max(q[2][i]).floor().min(size as f32 - 1.0)) as isize;
        for y in lo(1) as isize..=hi(1) {
            for x in lo(0) as isize..=hi(0) {
                if bary(&q, [x as f32, y as f32], -1e-4).is_some() {
                    let o = &mut owner[y as usize * size + x as usize];
                    if *o == u32::MAX {
                        *o = ti as u32;
                    }
                }
            }
        }
    }
    let rows: Vec<Vec<[u8; 3]>> = map_n(size, |y| {
        (0..size)
            .map(|x| {
                let o = owner[y * size + x];
                if o == u32::MAX {
                    return [0; 3];
                }
                let t = &tris[o as usize];
                let q = t.map(|k| [k.uv[0] * size as f32 - 0.5, k.uv[1] * size as f32 - 0.5]);
                let b = bary(&q, [x as f32, y as f32], -1.0).unwrap_or([1.0, 0.0, 0.0]);
                let mixv = |f: &dyn Fn(&BakeCorner) -> Vec3| {
                    add(add(scale(f(&t[0]), b[0]), scale(f(&t[1]), b[1])), scale(f(&t[2]), b[2]))
                };
                let p = mixv(&|k| k.p);
                let col = if !eyes.contains(&(o as usize)) {
                    let n = normalize(mixv(&|k| k.n));
                    let ao = t[0].ao * b[0] + t[1].ao * b[1] + t[2].ao * b[2];
                    let k = if l.old { skin_color(l, c, p, n, ao) } else { coat2::skin_color(l, c, p, n, ao) };
                    if (o as usize) < eyes.start {
                        k
                    } else {
                        let rim = t[0].rim * b[0] + t[1].rim * b[1] + t[2].rim * b[2];
                        match &l.face {
                            Some(f) if !l.old => {
                                let (o, r, ax) = f.eye;
                                let d = sub([p[0].abs(), p[1], p[2]], o);
                                coat2::lid_color(k, rim, dot(d, ax[1]) / r)
                            }
                            _ => mix(k, [0.075, 0.050, 0.045], step(0.015, -0.015, rim)),
                        }
                    }
                } else {
                    eye_color(l, c, p)
                };
                col.map(|v| (v * 255.0 + 0.5) as u8)
            })
            .collect()
    });
    let mut px: Vec<[u8; 3]> = rows.concat();
    let mut known: Vec<bool> = owner.iter().map(|&o| o != u32::MAX).collect();
    // Bleed past the chart borders, then a flat colour in what is left.
    for _ in 0..8 {
        let (was, old) = (known.clone(), px.clone());
        for y in 0..size {
            for x in 0..size {
                let i = y * size + x;
                if was[i] {
                    continue;
                }
                let (mut s, mut n) = ([0u32; 3], 0u32);
                for (dx, dy) in [(-1i32, 0i32), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)] {
                    let (a, b) = (x as i32 + dx, y as i32 + dy);
                    if a < 0 || b < 0 || a >= size as i32 || b >= size as i32 {
                        continue;
                    }
                    let j = b as usize * size + a as usize;
                    if was[j] {
                        for k in 0..3 {
                            s[k] += old[j][k] as u32;
                        }
                        n += 1;
                    }
                }
                if n > 0 {
                    px[i] = s.map(|v| (v / n) as u8);
                    known[i] = true;
                }
            }
        }
    }
    let fill = c.c1.map(|v| (v * 255.0) as u8);
    for (p, k) in px.iter_mut().zip(&known) {
        if !k {
            *p = fill;
        }
    }
    px.concat()
}

fn bary(q: &[[f32; 2]; 3], p: [f32; 2], tol: f32) -> Option<[f32; 3]> {
    let e = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    let area = e(q[0], q[1], q[2]);
    if area.abs() < 1e-12 {
        return None;
    }
    let b = [e(q[1], q[2], p) / area, e(q[2], q[0], p) / area, e(q[0], q[1], p) / area];
    b.iter().all(|&x| x >= tol).then_some(b)
}
