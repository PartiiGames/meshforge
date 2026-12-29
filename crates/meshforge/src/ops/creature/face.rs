//! The shaped parts of a face: eyelids and the line of the mouth.
//!
//! A face is a template ([`FaceTable`], one per species) laid over the head,
//! wherever the dials put it. The lids of an eye are one closed ring of
//! clean rows: from under the edge that lies on the eyeball, over the lid,
//! out to where it dips into the skin. It covers the edge of the socket cut
//! into the skin, which is as rough as the grid it came from.

use super::coat::openness;
use super::field::{cr, Field, Op};
use super::layout::{Frame, Layout};
use crate::math::{add, dot, normalize, scale, sub, Vec3};

/// Numbers of one species' face. Lengths of the eye are in eyeball radii,
/// the mouth is in head units.
pub(super) struct FaceTable {
    /// Half width of the eye opening, its height above and below the middle.
    pub open: [f32; 3],
    /// How far the outer corner of the eye drops, degrees.
    pub tilt: f32,
    /// Lid thickness, as a radius of the ball it wraps.
    pub lid: f32,
    /// Width of the dark edge of the upper and the lower lid.
    pub line: [f32; 2],
    /// Iris and pupil radius.
    pub iris: [f32; 2],
    /// Left half of the mouth, from under the nose to the corner.
    pub mouth: &'static [Vec3],
}

/// A face laid out in body units.
pub(super) struct Face {
    pub t: &'static FaceTable,
    /// Left eye: centre, ball radius, its axes (right, up, gaze), tilted.
    pub eye: (Vec3, f32, [Vec3; 3]),
    /// Left half of the mouth on the skin, and its share of the way.
    pub mouth: Vec<Vec3>,
}

/// Lid rows, from inside the ball over the lid to under the skin and back.
const ROWS: usize = 8;
const AROUND: usize = 24;
/// Triangles of the lids of both eyes.
pub(super) const LID_TRIANGLES: usize = 2 * 2 * ROWS * AROUND;

/// The lids of one eye.
pub(super) struct Lids {
    pub pos: Vec<Vec3>,
    pub nrm: Vec<Vec3>,
    pub tris: Vec<[u32; 3]>,
    pub ao: Vec<f32>,
    /// Distance from the lid's edge less the width of its dark line, eye
    /// radii: dark below 0.
    pub rim: Vec<f32>,
}

/// The head as if it had no sockets, for laying things on it.
pub(super) fn whole(l: &Layout) -> Field {
    Field { prims: l.field.prims[..l.parts.ear_root].iter().filter(|p| p.op == Op::Add).cloned().collect() }
}

/// The mouth line of `t` on the skin.
pub(super) fn mouth(t: &FaceTable, head: &Frame, skin: &Field, stretch: impl Fn(f32) -> f32) -> Vec<Vec3> {
    let m = t.mouth;
    let at = |i: isize| m[i.clamp(0, m.len() as isize - 1) as usize];
    let n = 6;
    let mut out = Vec::new();
    for i in 0..(m.len() - 1) as isize {
        for k in 0..n {
            let f = k as f32 / n as f32;
            out.push(std::array::from_fn(|j| cr(at(i - 1)[j], at(i)[j], at(i + 1)[j], at(i + 2)[j], f)));
        }
    }
    out.push(m[m.len() - 1]);
    out.iter()
        .map(|p: &Vec3| skin.project(head.to_body([p[0], p[1], stretch(p[2])]), 4, 0.004))
        .collect()
}

/// Lids of the left eye.
pub(super) fn lids(l: &Layout, f: &Face) -> Lids {
    let skin = whole(l);
    let (c, r, [gx, gy, g]) = f.eye;
    let [a, up, down] = f.t.open;
    let at = |x: f32, y: f32, h: f32| add(c, scale(add(add(scale(gx, x), scale(gy, y)), scale(g, h)), r));
    // Height of the head over the plane of the eye, along the gaze.
    let height = |x: f32, y: f32| {
        let mut h = 1.5;
        for _ in 0..24 {
            h = (h - 0.8 * skin.eval(at(x, y, h)) / r).clamp(-1.0, 1.5);
        }
        h.min(1.25)
    };
    let ball = |x: f32, y: f32, rad: f32| (rad * rad - x * x - y * y).max(0.01).sqrt();
    let n = ROWS * AROUND;
    let mut out = Lids { pos: vec![[0.0; 3]; n], nrm: vec![[0.0; 3]; n], tris: Vec::with_capacity(2 * n), ao: vec![1.0; n], rim: vec![-1.0; n] };
    for k in 0..AROUND {
        let b = std::f32::consts::TAU * k as f32 / AROUND as f32;
        let (s, co) = (libm::sinf(b), libm::cosf(b));
        let e = [a * co, if s > 0.0 { up } else { down } * s * (0.62 + 0.38 * s.abs())];
        let hi = s.max(0.0);
        let band = 0.30 + 0.16 * hi;
        let line = f.t.line[1] + (f.t.line[0] - f.t.line[1]) * (3.0 * hi).min(1.0);
        let lid = f.t.lid;
        for j in 0..ROWS {
            let w = [0.0f32, 0.0, 0.035, 0.12, band * 0.55, band * 0.80, band * 1.06, band * 1.06][j].min(band * 1.06);
            let (x, y) = (e[0] + co * w, e[1] + s * w);
            let h = match j {
                0 => ball(x, y, 0.93),
                1 => ball(x, y, 1.0 + 0.40 * (lid - 1.0)),
                // Up to the skin where the head rises beside the eye.
                2 => ball(x, y, 1.0 + 0.85 * (lid - 1.0)).max(height(x, y) - 0.04),
                7 => height(x, y) - 0.40,
                _ => height(x, y),
            };
            // Over the skin near the eye, under it at the rim.
            let over = [0.0, 0.0, 0.0, 0.05, 0.05, 0.02, -0.09, 0.0][j];
            let i = j * AROUND + k;
            let mut p = at(x, y, h);
            if over != 0.0 {
                p = add(p, scale(skin.normal(p, 0.0045), over * r));
            }
            let inward = add(scale(gx, -co), scale(gy, -s));
            out.pos[i] = p;
            out.nrm[i] = match j {
                0 => inward,
                1 => normalize(add(scale(g, 0.7), scale(inward, 0.7))),
                2 => normalize(add(skin.normal(p, 0.0045), scale(inward, 0.35))),
                7 => normalize(sub(scale(inward, -1.0), scale(g, 0.3))),
                _ => skin.normal(p, 0.0045),
            };
            if j >= 2 {
                // As open as the skin below, so that they match where they meet.
                out.ao[i] = openness(&skin, sub(p, scale(out.nrm[i], skin.eval(p))), out.nrm[i]);
            }
            if (1..7).contains(&j) {
                out.rim[i] = w - line;
            }
        }
    }
    let id = |j: usize, k: usize| ((j % ROWS) * AROUND + k % AROUND) as u32;
    for j in 0..ROWS {
        for k in 0..AROUND {
            out.tris.push([id(j, k), id(j + 1, k), id(j + 1, k + 1)]);
            out.tris.push([id(j, k), id(j + 1, k + 1), id(j, k + 1)]);
        }
    }
    out
}

/// Distance from `p` to the line `m` (either side of the face), and the
/// share of the way along it.
pub(super) fn along(m: &[Vec3], p: Vec3) -> (f32, f32) {
    let p = [p[0].abs(), p[1], p[2]];
    let (mut best, mut at) = (f32::MAX, 0.0);
    for (i, w) in m.windows(2).enumerate() {
        let (d, q) = (sub(w[1], w[0]), sub(p, w[0]));
        let t = (dot(q, d) / dot(d, d).max(1e-12)).clamp(0.0, 1.0);
        let e = sub(q, scale(d, t));
        let e = dot(e, e);
        if e < best {
            best = e;
            at = (i as f32 + t) / (m.len() - 1) as f32;
        }
    }
    (best.sqrt(), at)
}
