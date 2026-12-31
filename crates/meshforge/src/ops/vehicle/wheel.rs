//! A wheel about the x axis, its outer face towards +x: tyre, rim, spokes
//! and brake disc, each closed.

use super::layout::{at, TWIN};
use super::shell::{lerp, sincos, Look, Mat, Shell, Uv, P2, P3};
use super::tub::{trim, BLACK};
use std::f32::consts::TAU;

const RUBBER: P3 = [0.028, 0.028, 0.030];
const ALLOY: P3 = [0.50, 0.51, 0.53];
const STEEL: P3 = [0.30, 0.30, 0.31];

/// What fills the tyre.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Rim {
    /// Spokes.
    Alloy,
    /// A pressed disc with holes.
    Steel,
    /// The same without holes, painted light, in a tyre with lugs.
    Farm,
}

/// One wheel.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Spec {
    pub r: f32,
    /// Width of a tyre.
    pub w: f32,
    pub rim: Rim,
    /// Two tyres side by side.
    pub twin: bool,
    /// Lighter far away, where the bright edge of the rim is left out.
    pub pale: bool,
}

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

pub(super) fn wheel(b: &mut Shell, s: Spec, design: u32, detail: Detail) {
    let (r, h) = (s.r, 0.5 * s.w);
    let near = detail == Detail::Near;
    let step = |a: usize, m: usize, f: usize| match detail {
        Detail::Near => a,
        Detail::Mid => m,
        Detail::Far | Detail::Least => f,
    };
    let twin = s.twin && !matches!(detail, Detail::Far | Detail::Least);
    // Far away twin tyres are one wide one.
    let h = if s.twin && !twin { 0.5 * (2.0 * s.w + TWIN) } else { h };
    let far_away = matches!(detail, Detail::Far | Detail::Least);
    let n = if detail == Detail::Least {
        8
    } else if detail == Detail::Far && s.rim == Rim::Farm {
        18
    } else {
        step(if s.rim == Rim::Alloy { 26 } else { 22 }, 14, 12)
    };
    // Tyre: from the outer bead over the tread to the inner bead.
    // Working wheels have taller tyres.
    let low = if s.rim == Rim::Alloy { 1.0 } else { 0.86 };
    let rim = 0.72 * r * low;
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
    if s.rim != Rim::Alloy {
        let v0 = b.pos.len();
        turned(b, tyre, n, rubber, Some(&rows));
        steel(b, s, h, n, design, detail);
        if twin {
            let d = 0.5 * (s.w + TWIN);
            b.map_since(v0, |p| [p[0] + d, p[1], p[2]]);
            let v1 = b.pos.len();
            let look = Look { uv: Uv::Flat(at::PLAIN, 24.0), ..rubber };
            turned(b, far, 14, look, None);
            stub(b, [0.0; 2], 0.64 * r, [-0.6 * h, 0.35 * h], 8, trim("rim", BLACK));
            b.map_since(v1, |p| [p[0] - d, p[1], p[2]]);
        }
        return;
    }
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
    let wall = match (far_away, s.pale) {
        (false, _) => BLACK,
        (true, false) => [0.11, 0.115, 0.125],
        (true, true) => [0.33, 0.335, 0.35],
    };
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

/// A closed cylinder along x about `(y, z)`, from `x[0]` to `x[1]`.
fn stub(b: &mut Shell, c: P2, rad: f32, x: P2, n: usize, look: Look) {
    let ring = |x: f32| -> Vec<P3> {
        (0..n)
            .map(|i| {
                let (s, k) = sincos(TAU * i as f32 / n as f32);
                [x, c[0] + rad * k, c[1] + rad * s]
            })
            .collect()
    };
    b.loft(&[ring(x[0]), ring(x[1])], look);
}

/// The disc wheel inside a tyre: a dish, holes, a hub and its bolts; and the
/// lugs of a farm tyre.
fn steel(b: &mut Shell, s: Spec, h: f32, n: usize, design: u32, detail: Detail) {
    // Inside the taller tyre; the lugs go by the wheel's own radius.
    let (full, r) = (s.r, 0.86 * s.r);
    let farm = s.rim == Rim::Farm;
    let color = if farm { [0.62, 0.60, 0.53] } else { [0.42, 0.43, 0.45] };
    let look = metal("rim", color);
    let dark = trim("rim", BLACK);
    let far_away = matches!(detail, Detail::Far | Detail::Least);
    if far_away {
        if farm {
            // A dish in one piece: its slope catches the light as up close.
            let ring = |rad: f32, x: f32| -> Vec<P3> {
                (0..12)
                    .map(|i| {
                        let (sn, cs) = sincos(TAU * i as f32 / 12.0);
                        [x, rad * r * cs, rad * r * sn]
                    })
                    .collect()
            };
            b.loft(&[ring(0.735, -0.6 * h), ring(0.735, 0.86 * h), ring(0.56, 0.12 * h)], look);
            return;
        }
        stub(b, [0.0; 2], 0.73 * r, [-0.6 * h, 0.45 * h], 8, metal("rim", color.map(|c| 0.9 * c)));
        stub(b, [0.0; 2], 0.22 * r, [0.0, 0.66 * h], 5, look);
        return;
    }
    let lip = 0.735 * r;
    let dish = [[lip, 0.72 * h], [0.705 * r, 0.89 * h], [0.60 * r, 0.10 * h], [lip, -0.6 * h]];
    turned(b, &dish, n, look, None);
    let face = 0.16 * h;
    stub(b, [0.0; 2], 0.63 * r, [-0.6 * h, face], n / 2 * 2, look);
    let near = detail == Detail::Near;
    let count = if farm { [0, 5, 4] } else { [6, 8, 5] }[design as usize % 3];
    for i in 0..count {
        let (sn, cs) = sincos(TAU * i as f32 / count as f32);
        let at = [0.47 * r * cs, 0.47 * r * sn];
        stub(b, at, (0.62 * r / count as f32).min(0.1 * r), [-0.3 * h, face + 0.006 * r], if near { 7 } else { 5 }, dark);
    }
    stub(b, [0.0; 2], 0.20 * r, [-0.1 * h, 0.52 * h], if near { 12 } else { 8 }, look);
    if !near {
        return;
    }
    stub(b, [0.0; 2], 0.115 * r, [-0.2 * h, 0.74 * h], 10, metal("rim", STEEL));
    for i in 0..6 {
        let (sn, cs) = sincos(TAU * (i as f32 + 0.5) / 6.0);
        stub(b, [0.27 * r * cs, 0.27 * r * sn], 0.024 * r, [0.0, face + 0.05 * r], 4, metal("rim", STEEL));
    }
    if !farm {
        return;
    }
    // Lugs: bars from the middle of the tread out over the shoulder, those
    // of the two sides half a step apart. A multiple of four, so the wheel
    // reaches equally far up, down, forward and back.
    const LUGS: usize = 16;
    let v0 = b.pos.len();
    let look = Look { uv: Uv::Flat(at::PLAIN, 24.0), ..trim("tyre", RUBBER) };
    for side in [-1.0f32, 1.0] {
        for i in 0..LUGS {
            let a = TAU * (i as f32 + 0.25 * side) / LUGS as f32;
            let ring = |x: f32, a: f32, top: f32| -> Vec<P3> {
                [(-0.062, 0.90), (-0.042, top), (0.042, top), (0.062, 0.90)]
                    .iter()
                    .map(|&(da, k)| {
                        let (sn, cs) = sincos(a + da);
                        [side * x * h, full * k * cs, full * k * sn]
                    })
                    .collect()
            };
            // The middle leads: the tread is a row of arrows.
            b.loft(&[ring(-0.06, a, 1.055), ring(0.62, a - 0.15, 1.05), ring(1.03, a - 0.21, 0.97)], look);
        }
    }
    // The lugs carry the wheel: the whole tyre shrinks to its radius.
    let most = b.pos[v0..].iter().map(|p| p[1]).fold(0.0, f32::max);
    b.map_since(0, |p| [p[0], p[1] * full / most, p[2] * full / most]);
}
