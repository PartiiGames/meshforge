//! A wheel about the x axis, its outer face towards +x: tyre, rim, spokes
//! and brake disc, each closed.

use super::layout::{at, Lay};
use super::shell::{lerp, sincos, Look, Mat, Shell, Uv, P2, P3};
use super::tub::{trim, BLACK};
use std::f32::consts::TAU;

const RUBBER: P3 = [0.028, 0.028, 0.030];
const ALLOY: P3 = [0.50, 0.51, 0.53];
const STEEL: P3 = [0.30, 0.30, 0.31];

fn metal(tag: &'static str, color: P3) -> Look {
    Look {
        mat: Mat::Trim,
        tag,
        color,
        uv: Uv::Flat(at::DISC, 10.0),
    }
}

/// A ring turned about the x axis from a closed `(radius, x)` profile;
/// `px(point)`: its atlas row, when it is mapped around.
fn turned(
    b: &mut Shell,
    profile: &[P2],
    n: usize,
    look: Look,
    px: Option<&dyn Fn(usize) -> [f32; 3]>,
) {
    let f0 = b.faces.len();
    let k = profile.len();
    let rings: Vec<Vec<u32>> = (0..n)
        .map(|i| {
            let (s, c) = sincos(TAU * i as f32 / n as f32);
            let p: Vec<P3> = profile.iter().map(|p| [p[1], p[0] * c, p[0] * s]).collect();
            b.verts(&p)
        })
        .collect();
    for i in 0..n {
        let j = (i + 1) % n;
        for a in 0..k {
            let c = (a + 1) % k;
            let v = [rings[i][a], rings[i][c], rings[j][c], rings[j][a]];
            match px {
                // `[row of the first point, row of the second, repeats]`
                Some(f) => {
                    let [y0, y1, m] = f(a);
                    let (u0, u1) = (
                        at::TREAD[2] * m * i as f32 / n as f32,
                        at::TREAD[2] * m * (i + 1) as f32 / n as f32,
                    );
                    b.face_px(&v, &[[u0, y0], [u0, y1], [u1, y1], [u1, y0]], look);
                }
                None => b.face(&v, look),
            }
        }
    }
    b.outward(f0);
}

/// How much of a wheel is modelled.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Detail {
    /// A road wheel up close.
    Near,
    /// The spare on the roof.
    Mid,
    /// Far away.
    Far,
    /// The spare, far away.
    Least,
}

pub(super) fn wheel(b: &mut Shell, l: &Lay, r: f32, design: u32, detail: Detail) {
    let h = 0.5 * l.s.wheel_w;
    let near = detail == Detail::Near;
    let step = |a: usize, m: usize, f: usize| match detail {
        Detail::Near => a,
        Detail::Mid => m,
        Detail::Far | Detail::Least => f,
    };
    let far_away = matches!(detail, Detail::Far | Detail::Least);
    let n = if detail == Detail::Least {
        8
    } else {
        step(26, 14, 12)
    };
    // Tyre: from the outer bead over the tread to the inner bead.
    let rim = 0.72 * r;
    let full: &[P2] = &[
        [rim, 0.80 * h],
        [lerp(rim, r, 0.45), h],
        [lerp(rim, r, 0.90), 0.93 * h],
        [r, 0.70 * h],
        [r, -0.70 * h],
        [lerp(rim, r, 0.90), -0.95 * h],
        [rim, -0.90 * h],
    ];
    let far: &[P2] = &[
        [rim, 0.80 * h],
        [lerp(rim, r, 0.7), h],
        [r, 0.70 * h],
        [r, -0.70 * h],
        [rim, -h],
    ];
    let tyre = if near { full } else { far };
    let (tw, tt) = (at::WALL, at::TREAD);
    let rows = |a: usize| -> [f32; 3] {
        let p = |i: usize| tyre[i % tyre.len()];
        let (p, q) = (p(a), p(a + 1));
        // The tread band covers everything outside 0.9 of the wall.
        let on = |p: P2| p[0] >= lerp(rim, r, 0.89);
        if on(p) && on(q) {
            let y = |x: f32| tt[1] + 4.0 + (0.5 - 0.5 * x / h) * (tt[3] - 8.0);
            [y(p[1]), y(q[1]), 1.0]
        } else {
            let y = |x: f32| tw[1] + tw[3] - 4.0 - (x - rim) / (r - rim) * (tw[3] - 8.0);
            [y(p[0]), y(q[0]) + if a == tyre.len() - 1 { 3.0 } else { 0.0 }, 1.0]
        }
    };
    let rubber = Look {
        mat: Mat::Trim,
        tag: "tyre",
        color: RUBBER,
        uv: Uv::Given,
    };
    turned(b, tyre, n, rubber, Some(&rows));

    // Rim: lip and dish, open to the middle at the front.
    let lip = 0.735 * r;
    let dish: &[P2] = if !near {
        &[[lip, 0.70 * h], [0.67 * r, 0.80 * h], [0.62 * r, -0.10 * h], [lip, -0.6 * h]]
    } else {
        &[
            [lip, 0.70 * h],
            [0.705 * r, 0.875 * h],
            [0.665 * r, 0.78 * h],
            [0.640 * r, -0.10 * h],
            [lip, -0.6 * h],
        ]
    };
    if !far_away {
        turned(b, dish, n, metal("rim", ALLOY), None);
    }
    // Its back wall and the brake disc in front of it.
    let plate = |b: &mut Shell, rad: f32, x0: f32, x1: f32, m: usize, look: Look| {
        let f0 = b.faces.len();
        let ring = |x: f32| -> Vec<P3> {
            (0..m)
                .map(|i| {
                    let (s, c) = sincos(TAU * i as f32 / m as f32);
                    [x, rad * c, rad * s]
                })
                .collect()
        };
        let (a, e) = (b.verts(&ring(x0)), b.verts(&ring(x1)));
        for i in 0..m {
            let j = (i + 1) % m;
            b.face(&[a[i], a[j], e[j], e[i]], look);
        }
        b.face(&a.iter().rev().copied().collect::<Vec<_>>(), look);
        b.face(&e, look);
        // Side and lids agree; one test turns them all.
        b.outward(f0);
    };
    let back = if far_away { 0.35 * h } else { -0.12 * h };
    // Far away the wall has the mean colour of what is left out between the
    // spokes: brake disc, dish and the dark behind them.
    let wall = if far_away { [0.11, 0.115, 0.125] } else { BLACK };
    plate(b, 0.73 * r, -0.6 * h, back, step(14, 8, 6), trim("rim", wall));
    if near {
        plate(b, 0.46 * r, -0.2 * h, 0.08 * h, 16, metal("brake", STEEL));
    }
    // Hub and spokes.
    let round = if detail == Detail::Least { 3 } else { step(10, 6, 4) };
    plate(b, 0.135 * r, -0.25 * h, 0.66 * h, round, metal("rim", ALLOY));
    if near {
        plate(b, 0.075 * r, 0.5 * h, 0.72 * h, 8, trim("rim", BLACK));
    }
    let (count, split): (usize, f32) = match design % 3 {
        0 if !far_away => (5, 0.17),
        0 => (5, 0.0),
        _ if far_away => (if detail == Detail::Least { 4 } else { 5 }, 0.0),
        1 => (10, 0.0),
        _ => (8, 0.0),
    };
    // Near: every spoke a tapered bar; split ones in pairs.
    let bars: Vec<(f32, f32)> = if split > 0.0 {
        (0..count)
            .flat_map(|i| {
                let a = TAU * i as f32 / count as f32;
                [(a, -split), (a, split)]
            })
            .collect()
    } else {
        (0..count).map(|i| (TAU * i as f32 / count as f32, 0.0)).collect()
    };
    let wide: [f32; 2] = match design % 3 {
        _ if far_away => [0.075, 0.12],
        0 => [0.050, 0.042],
        1 => [0.040, 0.048],
        _ => [0.050, 0.085],
    };
    for (i, (a, off)) in bars.into_iter().enumerate() {
        // Neighbours meet at the hub: not in one plane.
        let back = if i % 2 == 1 { 0.015 * h } else { 0.0 };
        let ring = |rad: f32, da: f32, w: f32, x: f32, t: f32| -> Vec<P3> {
            let (s, c) = sincos(a + da);
            // Radial direction (y, z) = (c, s), tangent (-s, c).
            let q = |u: f32, x: f32| [x - back, rad * c - u * s, rad * s + u * c];
            let k = 0.45 * w;
            if !near {
                vec![q(-w, x), q(w, x), q(w, x - t), q(-w, x - t)]
            } else {
                vec![
                    q(-w, x - 0.7 * t),
                    q(-w + k, x),
                    q(w - k, x),
                    q(w, x - 0.7 * t),
                ]
            }
        };
        let t = 0.26 * h;
        let mid = 0.9 * wide[0].min(wide[1]) * r;
        let mut rings = vec![
            ring(0.115 * r, off * 0.4, wide[0] * r, 0.56 * h, t),
            ring(0.40 * r, off * 0.8, mid, 0.62 * h, t),
            ring(0.685 * r, off, wide[1] * r, 0.74 * h, t),
        ];
        if !near {
            rings.remove(1);
        }
        b.loft(&rings, metal("rim", ALLOY));
    }
}
