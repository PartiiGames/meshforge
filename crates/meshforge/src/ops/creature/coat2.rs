//! The coat of today's animals (spec version 2): soft clean borders, eyes in
//! the main colour, markings that follow the head. [`super::coat`] holds
//! what both versions share, and the coat of version 1.

use super::coat::{mix, noise, patches, spots, step, Coat, Rgb, PALE};
use super::face;
use super::layout::Layout;
use super::spec::{CoatPattern, EarShape, Species};
use crate::math::{add, dot, normalize, scale, sub, Vec3};

const DARK: Rgb = [0.14, 0.10, 0.09];
const PINK: Rgb = [0.86, 0.60, 0.53];

/// 1 on a band around every whole number of `x`, `w` (0..1) of the way wide;
/// none where `w` is 0.
fn bands(x: f32, w: f32) -> f32 {
    let tri = ((x - x.floor()) * 2.0 - 1.0).abs();
    step(1.0 - w, 1.0 - w + 0.13, tri)
}

/// Colour of the skin at `p` with normal `n` and openness `ao` (0..1).
pub(super) fn skin_color(l: &Layout, c: &Coat, p: Vec3, n: Vec3, ao: f32) -> Rgb {
    let (dog, cat, fox) = (l.species == Species::Dog, l.species == Species::Cat, l.species == Species::Fox);
    let sx = if p[0] < 0.0 { -1.0f32 } else { 1.0 };
    let h = l.head.to_head(p);
    let (hx, hy) = (h[0].abs(), h[1]);
    // Along the face as if the muzzle had its usual length.
    let hz = if h[2] > l.muzzle[0] { l.muzzle[0] + (h[2] - l.muzzle[0]) / l.muzzle_stretch } else { h[2] };
    let hn = [n[0] * sx, dot(n, l.head.y), dot(n, l.head.z)];
    let near_head = h[2] > -0.25 && hy.abs() < 0.6;
    let on_head = step(-0.06, 0.03, h[2] + 0.4 * hy.min(0.0)) * step(0.50, 0.40, hy.abs());
    let torso = 1.0 - on_head;
    let prim = |i: usize| l.field.prims[i].eval(p);

    // Hair direction: back along the body, down the legs, back over the head.
    let leg = step(l.elbow_y + 0.10, l.elbow_y - 0.05, p[1]);
    let flow = if near_head && on_head > 0.5 {
        scale(l.head.z, -1.0)
    } else {
        normalize(add(scale(normalize([0.0, -0.30, -1.0]), 1.0 - leg), [0.0, -leg, 0.0]))
    };
    let q = sub(p, scale(flow, dot(p, flow) * 0.88));
    let fine = noise(scale(q, 105.0), 11) * 0.40 + noise(scale(q, 48.0), 12) * 0.32 + noise(scale(q, 24.0), 14) * 0.28;
    let soft = noise(scale(p, 6.0), 13);
    // Borders swing gently and end in short locks.
    let wob = noise(scale(p, 8.0), c.seed ^ 21) - 0.5 + 0.30 * (noise(scale(q, 32.0), c.seed ^ 22) - 0.5);

    // Height on the trunk, 0 at the belly and 1 at the back.
    let t = (p[1] - l.mid[0]) / (l.mid[1] - l.mid[0]);
    let root = l.tail[0][2];
    let tail = l.parts.tail.0;
    let on_tail = if p[2] < root + 0.05 { step(0.03, 0.0, (tail..l.parts.tail.1).map(prim).fold(f32::MAX, f32::min)) * step(root + 0.01, root - 0.04, p[2]) } else { 0.0 };
    let [tail_u, tail_v, tail_f] = if on_tail > 0.0 { l.field.prims[tail].within(p) } else { [0.0; 3] };
    // Distance from the eye, in its radii.
    let (eo, er, _) = l.eye;
    let eye = sub(p, [eo[0] * sx, eo[1], eo[2]]);
    let eye = dot(eye, eye).sqrt() / er;
    let ears = &l.field.prims[l.parts.ear];
    let ear = if near_head { ears.eval(p) } else { 1.0 };
    let on_ear = step(0.010, 0.003, ear);

    // Pale parts every species can have.
    let face_low = {
        // The line under which the face is pale: up over the muzzle, down
        // along the cheek.
        let line = if dog {
            // The muzzle and the jaw; the cheeks and the eyes stay dark.
            let side = hz - 0.130 - 0.8 * hy;
            hy + side.min(0.034 + 0.9 * (0.035 - hx).max(0.0) - hy)
        } else if fox {
            0.006 + 0.10 * (hz - 0.10) + 0.10 * (hx - 0.06).max(0.0)
        } else {
            -0.022 + 0.42 * (hz - 0.12) - 0.25 * hx
        };
        let low = step(0.004, -0.004, hy - line - 0.020 * wob);
        // A fox keeps its colour along the bridge of the nose.
        let low = if fox { low.max(step(0.030, 0.010, hy) * step(0.10, 0.16, hz) * step(0.80, 0.50, hn[1])) } else { low };
        // The white of a fox's cheeks ends in points.
        let from = if fox { -0.07 + 0.14 * (noise([hy * 26.0, 3.5, 0.5 + sx], c.seed ^ 27) - 0.5) } else { 0.0 };
        low * step(from, from + if fox { 0.02 } else { 0.06 }, h[2]) * on_head * if dog { step(1.50, 1.62, eye) } else { step(1.25, 1.50, eye) }
    };
    let blaze = {
        // From the muzzle to a point on the forehead.
        let up = ((hy - 0.050) / 0.108).clamp(0.0, 1.0);
        let half = 0.019 * (1.0 - up * up) * (1.0 - 0.35 * up) + 0.006 * wob;
        step(0.0025, -0.0025, hx - half) * step(0.02, 0.05, hy) * step(0.166, 0.150, hy) * step(0.07, 0.10, h[2]) * on_head
    };
    // A bib: from the chin down the chest, to a point between the legs.
    let front = {
        let d = ((0.85 - t) / 0.85).max(0.0);
        let half = l.chest * 0.76 * (1.0 - d * d).max(0.0).sqrt() * (1.0 - 0.78 * step(0.78, 1.25, t));
        step(0.005, -0.005, p[0].abs() + 0.05 * wob - half) * step(0.0, 0.25, n[2]) * step(0.20, 0.26, p[2]) * (1.0 - on_ear)
            * torso.max(step(-0.04, -0.06, hy))
    };
    let on_limb = l.parts.limbs.iter().chain(&l.parts.masses).map(|&i| prim(i)).fold(f32::MAX, f32::min);
    let belly = step(0.30, 0.12, t + 0.18 * wob) * step(-0.50, -0.75, n[1] + 0.12 * wob) * torso * step(0.01, 0.03, on_limb);
    let low = p[1] + 0.045 * wob;
    let sock = |k: f32, soft: f32| {
        let top = if p[2] > 0.0 { l.wrist_y } else { l.ankle_y * 0.86 } * k;
        step(top + soft, top - soft, low)
    };
    // Long points around a brush, each a line along the tail: no islands.
    let locks = if fox && on_tail > 0.0 {
        let e = scale([tail_u, tail_v, 0.0], 1.0 / (tail_u * tail_u + tail_v * tail_v).sqrt().max(1e-3));
        0.26 * (noise(add(scale(e, 2.6), [7.0; 3]), c.seed ^ 23) - 0.5) + 0.12 * (noise(add(scale(e, 7.0), [9.0; 3]), c.seed ^ 26) - 0.5)
    } else {
        0.0
    };
    let tail_tip = |at: f32| step(at - 0.02, at + 0.02, tail_f + 0.05 * wob + locks) * on_tail;

    // The second colour.
    let m = match c.pattern {
        CoatPattern::Solid => 0.0,
        CoatPattern::Belly => {
            let own = if dog { blaze.max(sock(0.84, 0.007)).max(tail_tip(0.74)) } else if fox { tail_tip(0.66) } else { sock(0.74, 0.007) };
            face_low.max(front).max(belly).max(own)
        }
        CoatPattern::Saddle => {
            let back = step(0.44, 0.56, t + 0.30 * wob) * (1.0 - leg) * torso;
            let cap = step(0.075, 0.105, hy + 0.02 * wob) * on_head * step(0.13, 0.07, h[2]);
            back.max(on_tail * step(-0.6, 0.0, n[1])).max(cap)
        }
        CoatPattern::Patches => {
            let v = patches(p, c.seed);
            // The face gets a blaze, not a patch edge.
            step(0.515, 0.545, v + 0.04 * wob + (0.35 + 0.35 * blaze.max(face_low) - v) * on_head)
        }
        CoatPattern::Spots => spots(p, c.seed) * (1.0 - face_low),
        CoatPattern::Stripes => {
            // Bands from the spine down to a point, each of its own length
            // and width, with an edge of short hairs.
            let warp = 0.60 * (noise(scale(p, 5.0), c.seed ^ 7) - 0.5);
            let hairs = 0.16 * (noise(scale(p, 70.0), c.seed ^ 24) - 0.5) + 0.30 * wob * step(0.9, 0.4, t);
            let along = p[2] * 7.2 + 0.9 * p[1] + warp;
            let own = |salt: u32| noise([(along + 0.5).floor() * 1.37 + 0.5, 0.5 + sx, 0.5], c.seed ^ salt);
            let end = 0.02 + 0.55 * own(8);
            let wide = (0.34 + 0.22 * own(25)) * step(end, end + 0.75, t).sqrt();
            let flank = bands(along + 0.35 * hairs, wide) * (1.0 - leg) * torso * (1.0 - on_tail);
            let spine = step(0.034, 0.022, p[0].abs()) * step(0.88, 0.98, t) * torso * (1.0 - on_tail);
            let legs = bands(p[1] * 9.5 + 0.6 * warp + 0.6 * n[2] * n[2] + 0.35 * hairs, 0.42 * step(-1.1, 0.3, n[0] * sx)) * leg * step(0.10, 0.16, p[1]);
            let rings = bands(tail_f * 5.5 + 0.35 + 0.35 * hairs, 0.46).max(step(0.84, 0.88, tail_f)) * on_tail;
            // The forehead: a line from each eye and one between them.
            let up = ((hy - 0.095) / 0.09).clamp(0.0, 1.0);
            let line = |x: f32, w: f32| step(0.0025, -0.0025, (hx - x).abs() - w * (0.35 + 0.65 * up));
            let brow = line(0.0, 0.007).max(line(0.022 + 0.012 * up, 0.0065)).max(line(0.052 + 0.020 * up, 0.006))
                * step(0.098, 0.112, hy) * step(0.02, 0.06, h[2]) * on_head;
            // Two streaks back from the eye.
            let s = hy + 0.30 * (h[2] - 0.10);
            let streak = |y: f32| step(0.0025, -0.0025, (s - y).abs() - 0.0075 * step(0.085, 0.120, hx) * step(-0.01, 0.05, h[2]));
            let cheek = streak(0.050).max(streak(0.018)) * step(0.095, 0.105, hx) * on_head;
            flank.max(legs).max(rings).max(spine).max(brow.max(cheek) * (1.0 - on_ear))
        }
        CoatPattern::Socks => sock(0.84, 0.007).max(blaze),
    };
    let floppy = l.ear_shape == EarShape::Floppy;
    // Ears keep the main colour.
    let m = if c.pattern == CoatPattern::Spots { m } else { m * (1.0 - on_ear) };
    // A dog's back is darker, down to a ragged line on the flank. It is part
    // of the pattern: as strong, and tinted as `coat2` is beside its default.
    let c1 = if dog && c.pattern == CoatPattern::Belly {
        let hair = 0.34 * wob + 0.10 * (noise(scale(q, 60.0), c.seed ^ 28) - 0.5);
        let shade = [0, 1, 2].map(|i| c.c1[i] * 0.40 * (c.c2[i] / PALE[i]));
        mix(c.c1, shade, 0.85 * step(0.60, 0.68, t + hair) * step(1.30, 1.18, t + hair) * torso * (1.0 - on_ear) * c.amount)
    } else {
        c.c1
    };
    let mut k = mix(c1, c.c2, m * c.amount);
    if cat && c.pattern == CoatPattern::Stripes {
        let pale = mix(c.c1, [1.0, 0.97, 0.92], 0.80);
        let ring = 0.55 * step(1.75, 1.35, eye);
        k = mix(k, pale, face_low.max(front).max(belly).max(sock(0.62, 0.006)).max(ring) * (1.0 - on_ear));
    }
    if fox {
        k = mix(k, DARK, sock(1.32, 0.030));
    }

    // Darker along the back, lighter below; a richer crown.
    let back = 0.82 + 0.22 * step(1.0, 0.35, t).max(leg);
    k = scale(k, back * torso + (1.03 - 0.10 * step(0.10, 0.17, hy)) * on_head);
    let mut strand = 0.24;

    if p[1] < 0.055 {
        // Lines between the toes.
        let (mut d1, mut d2) = (f32::MAX, f32::MAX);
        for base in [l.parts.feet.0, l.parts.feet.0 + 5] {
            for i in 1..5 {
                let d = prim(base + i);
                (d1, d2) = if d < d1 { (d, d1) } else { (d1, d2.min(d)) };
            }
        }
        let gap = step(0.0045, 0.0015, d2 - d1) * step(0.012, 0.004, d1) * step(-0.1, 0.4, n[2]);
        k = scale(k, 1.0 - 0.50 * gap);
    }

    if near_head {
        if floppy {
            // The shadow of a hanging ear on the cheek beside it.
            k = scale(k, 1.0 - 0.42 * step(0.034, 0.004, ear) * (1.0 - on_ear) * step(0.16, 0.10, hy));
        }
        if on_ear > 0.0 {
            let [u, v, f] = ears.within(p);
            let f = if floppy { f } else { ears.chord(p) };
            if floppy {
                // Darker towards the tip; the side to the cheek is bare.
                let inner = step(0.25, 0.65, v) * step(0.95, 0.75, u.abs()) * step(0.25, 0.45, f);
                k = scale(k, 1.0 - (0.24 + 0.20 * step(0.10, 0.85, f)) * on_ear);
                k = mix(k, mix(PINK, c.c1, 0.35), inner * on_ear * 0.8);
            } else {
                // The hollow opens forward: bare skin inside a rim of fur.
                let edge = 0.74 - 0.30 * f;
                let inner = step(0.05, -0.35, v) * step(edge + 0.10, edge - 0.10, u.abs() + 0.10 * wob) * step(0.06, 0.40, f) * step(0.94, 0.84, f) * on_ear;
                let bare = if fox { mix([0.98, 0.90, 0.82], PINK, 0.25) } else { mix(PINK, c.c1, 0.12) };
                k = mix(k, scale(bare, 0.80 + 0.25 * f), inner);
                strand *= 1.0 - 0.7 * inner;
                if fox {
                    k = mix(k, DARK, step(0.0, 0.35, v) * step(0.42, 0.58, f + 0.06 * wob) * on_ear);
                }
            }
        }
        // Mouth: one curve, thinner towards the corner, and the line from
        // the nose down to it.
        let nose = &l.field.prims[l.parts.nose];
        let (nc, nr) = (l.head.to_head(nose.center()), scale(nose.radii(), 1.0 / l.head.s));
        if let Some(f) = l.face.as_ref().filter(|_| hy < 0.06 && h[2] > 0.08) {
            let (d, at) = face::along(&f.mouth, p);
            let w = l.head.s * (0.0031 - 0.0014 * at);
            let start = l.head.to_head(f.mouth[0]);
            let split = step(0.0036, 0.0018, hx) * step(start[1] - 0.001, start[1] + 0.002, hy) * step(nc[1], nc[1] - 0.004, hy) * step(nc[2] - 0.05, nc[2] - 0.03, h[2]);
            // A soft fold beside the line gives the lip some depth.
            k = scale(k, 1.0 - 0.16 * step(w * 4.0, w, d) * (1.0 - at));
            k = mix(k, scale(DARK, 0.8), step(w * 1.25, w * 0.75, d).max(split * 0.9) * 0.88);
        }
        // Nose leather and nostrils.
        let on = step(0.0045, 0.0015, prim(l.parts.nose));
        if on > 0.0 {
            let r = [h[0] / nr[0], (hy - nc[1]) / nr[1], (h[2] - nc[2]) / nr[2]];
            let e = ((r[0].abs() - 0.50) / 0.20, (r[1] + 0.16) / 0.24);
            let hole = step(1.2, 0.7, (e.0 * e.0 + e.1 * e.1).sqrt()) * step(0.0, 0.3, r[2]);
            let shine = 0.22 * step(0.35, 0.95, hn[1]);
            k = mix(k, mix(add(c.nose, [shine; 3]), scale(c.nose, 0.18), hole), on);
            strand *= 1.0 - on;
        }
    }

    let tone = (1.0 + strand * (fine - 0.5) + 0.10 * (soft - 0.5)) * (0.55 + 0.45 * ao);
    k.map(|x| (x * tone).clamp(0.0, 1.0))
}

/// Colour of a lid over the skin colour `k`: `rim` past its edge and `up`
/// from the middle of the eye, both in eye radii.
pub(super) fn lid_color(k: Rgb, rim: f32, up: f32) -> Rgb {
    let upper = step(0.10, 0.50, up);
    // The upper lid is a little darker up to the fold above it.
    let k = scale(k, 1.0 - upper * (0.14 * step(0.24, 0.16, rim) + 0.14 * step(0.060, 0.015, (rim - 0.19).abs())));
    mix(k, [0.075, 0.050, 0.045], step(0.018, -0.018, rim))
}

/// Colour of the eye at (x, y) across the gaze, in its radii.
pub(super) fn eye_color(c: &Coat, slit: bool, iris: [f32; 2], x: f32, y: f32, front: bool) -> Rgb {
    let rad = (x * x + y * y).sqrt() + if front { 0.0 } else { 1.0 };
    let pupil = if slit {
        ((x / iris[1]) * (x / iris[1]) + (y / 0.66) * (y / 0.66)).sqrt()
    } else {
        rad / iris[1]
    };
    // Light falls in from above and lights the lower half of the iris.
    let lit = scale(c.eye, 0.80 + 0.95 * step(0.35, -0.80, y));
    let mut k = mix(lit, scale(c.eye, 0.22), step(iris[0] - 0.20, iris[0], rad));
    k = mix(k, [0.90, 0.87, 0.83], step(iris[0], iris[0] + 0.05, rad));
    k = mix([0.015, 0.012, 0.012], k, step(0.90, 1.12, pupil));
    // The upper lid's shadow.
    k = scale(k, 1.0 - 0.55 * step(0.20, 0.80, y));
    let spot = |cx: f32, cy: f32, r: f32| step(r, r * 0.8, ((x - cx) * (x - cx) + (y - cy) * (y - cy)).sqrt());
    mix(k, [1.0; 3], spot(0.25, 0.30, 0.20).max(0.45 * spot(-0.30, -0.36, 0.12)))
}
