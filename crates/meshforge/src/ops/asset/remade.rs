//! The props that look different since 0.8.0: staircase, bridge, potion
//! bottle, sword, axe, rock and lantern. Their looks of 0.7.0 stay in [`super::items`],
//! [`super::outdoor`], [`super::nature`] and [`super::props`], for [`super::asset_070`].

use super::build::{cross, dot, norm, sincos, sub};
use super::buildings::STONE;
use super::containers::{METAL, WOOD_DARK};
use super::furniture::WOOD;
use super::items::{
    axe_handle, sword_grip, BOTTLE_GLASS, BOTTLE_GLASS_FLAT, CORK, LEATHER, POTION, POTION_FLAT,
    STEEL,
};
use super::nature::{seed_of, stone, Rng};
use super::props::{arc, CANVAS, FLAME, LANTERN_GLASS};
use super::{size_of, AssetKind, AssetMaterial, AssetParams, Builder, DEF_SEGMENTS};
use crate::ops::ShapeError;
use std::f32::consts::{PI, TAU};

type P3 = [f32; 3];

/// Bright steel that shows its own colour: a mirror shows the sky and the
/// ground, and reads as glass (or, without either, black).
const BLADE: AssetMaterial = AssetMaterial {
    color: [0.60, 0.63, 0.68, 1.0],
    metallic: 0.35,
    roughness: 0.38,
    ..STEEL
};
const BRASS: AssetMaterial = AssetMaterial {
    name: "brass",
    color: [0.50, 0.31, 0.09, 1.0],
    metallic: 0.45,
    roughness: 0.38,
    emissive: None,
};
const CLEAR_GLASS: AssetMaterial = AssetMaterial {
    color: [0.10, 0.30, 0.28, 0.24],
    ..BOTTLE_GLASS
};
const DEEP_POTION: AssetMaterial = AssetMaterial {
    color: [0.34, 0.015, 0.46, 1.0],
    emissive: Some([0.03, 0.001, 0.05]),
    ..POTION
};
const ROCK: AssetMaterial = AssetMaterial {
    name: "rock",
    color: [0.37, 0.355, 0.335, 1.0],
    ..STONE
};
const DARK_IRON: AssetMaterial = AssetMaterial {
    name: "dark_iron",
    color: [0.115, 0.12, 0.135, 1.0],
    metallic: 0.4,
    roughness: 0.42,
    emissive: None,
};
/// Tone of the timbers that carry, beside the boards one walks on.
const TIMBER: f32 = 0.55;

fn box_at(b: &mut Builder, c: P3, h: P3) {
    b.cuboid(
        [0, 1, 2].map(|k| c[k] - h[k]),
        [0, 1, 2].map(|k| c[k] + h[k]),
    );
}

/// A square post from `y0` to `y1` about (`x`, `z`), `w` wide with its cap.
fn capped(b: &mut Builder, x: f32, z: f32, y0: f32, y1: f32, w: f32) {
    let cap = (0.35 * w).min(0.2 * (y1 - y0));
    if b.far {
        box_at(
            b,
            [x, 0.5 * (y0 + y1), z],
            [0.5 * w, 0.5 * (y1 - y0), 0.5 * w],
        );
        return;
    }
    let mid = y1 - 0.5 * cap;
    box_at(
        b,
        [x, 0.5 * (y0 + mid), z],
        [0.42 * w, 0.5 * (mid - y0), 0.42 * w],
    );
    box_at(b, [x, mid, z], [0.5 * w, 0.5 * cap, 0.5 * w]);
}

/// Wooden stairs up to a landing on four legs: treads between two
/// stringers, and with `rails` a newel at the foot, balusters and handrails
/// on both sides. Tags: `treads` (the landing's boards too), `stringers`,
/// `posts` (legs, balusters and braces too), `handrails`.
pub(crate) fn staircase(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let [w, h, d] = size_of(AssetKind::Staircase, p);
    let rails = p.rails.unwrap_or(true);
    let rail_h = if rails { (0.3 * h).min(0.9) } else { 0.0 };
    let top = h - rail_h;
    let n = super::outdoor::steps_of(p, top)?;
    let (hx, hz) = (0.5 * w, 0.5 * d);
    // The landing takes the place of the last tread and two more.
    let (rise, run) = (top / n as f32, d / (n + 2) as f32);
    // Many steps do not make the posts thin.
    let pw = (0.125 * w)
        .min(0.5 * run)
        .min(0.12 * h)
        .max(0.1 * w.min(h).min(d));
    let xp = hx - 0.5 * pw;
    let tt = (0.3 * rise).min(0.8 * pw);
    let front = if rails { hz - 0.12 * pw } else { hz };
    let edge = hz - (n - 1) as f32 * run;
    b.part(&["treads"], WOOD);
    for i in 0..n - 1 {
        let y1 = (i + 1) as f32 * rise;
        let z0 = hz - (i + 1) as f32 * run;
        // The nose reaches over the tread below.
        let z1 = if i == 0 {
            front - 0.02 * run
        } else {
            hz - (i as f32 - 0.1) * run
        };
        if b.far {
            // A wedge: its underside rises to the back.
            let at = |x: f32| vec![[x, y1, z0], [x, y1, z1], [x, y1 - tt, z1]];
            b.loft(&[at(-xp), at(xp)]);
            continue;
        }
        b.cuboid([-xp, y1 - tt, z0], [xp, y1, z1]);
    }
    let boards = if b.far { 1 } else { 4 };
    let bd = (edge + hz) / boards as f32;
    for i in 0..boards {
        let z = -hz + i as f32 * bd;
        let nose = if i + 1 == boards {
            0.1 * run
        } else {
            -0.03 * bd
        };
        b.cuboid([-xp, top - tt, z + 0.02 * bd], [xp, top, z + bd + nose]);
    }
    // The stringers: a band along the slope above the noses, clipped by the
    // ground, the front and the landing, whose frame goes on from there.
    let zt = -hz + 0.5 * pw;
    let zf = (edge - 0.5 * pw).max(zt + 0.5 * pw);
    let k = rise / run;
    let m = 0.3 * rise;
    let depth = 2.5 * rise;
    let yc = top - 0.45 * tt;
    let low = rise + m - depth + k * (hz - zf);
    let foot = hz - (depth - rise - m) / k;
    let mut prof = vec![
        [front, 0.0],
        [front, rise + m],
        [hz - (yc - rise - m) / k, yc],
        [zf, yc],
    ];
    if low > 0.05 * rise {
        prof.extend([[zf, low], [foot, 0.0]]);
    } else {
        prof.push([zf, 0.0]);
    }
    b.part(&["stringers"], WOOD_DARK);
    let f0 = b.face_mark();
    for s in [-1.0f32, 1.0] {
        let (x0, x1) = (s * xp - 0.3 * pw, s * xp + 0.3 * pw);
        let f = b.face_mark();
        b.prism_x(&prof, None, x0, x1);
        b.grain_uvs(f, norm([0.0, k, -1.0]), b.last_shift());
        let lh = (1.2 * rise).min(0.4 * top);
        b.cuboid(
            [x0 + 0.02 * pw, yc - lh, zt],
            [x1 - 0.02 * pw, yc - 0.02 * tt, zf],
        );
    }
    b.tone_since(f0, TIMBER);
    b.part(&["posts"], WOOD_DARK);
    let f0 = b.face_mark();
    let legs = if rails { h } else { yc };
    let zn = hz - 0.5 * pw;
    for x in [-xp, xp] {
        if rails {
            capped(b, x, zn, 0.0, rise + rail_h, pw);
        }
        for z in [zf, zt] {
            if rails {
                capped(b, x, z, 0.0, legs, pw);
            } else {
                box_at(b, [x, 0.5 * legs, z], [0.5 * pw, 0.5 * legs, 0.5 * pw]);
            }
        }
        // A tie along the landing's side.
        let y = 0.4 * top;
        b.beam(
            [x, y, zt],
            [x, y, zf],
            [1.0, 0.0, 0.0],
            0.24 * pw,
            0.42 * pw,
        );
    }
    // At the back a tie, and a beam under the boards on two knees.
    let y = 0.36 * top;
    b.beam(
        [-xp, y, zt],
        [xp, y, zt],
        [0.0, 0.0, 1.0],
        0.23 * pw,
        0.4 * pw,
    );
    let lh = (1.2 * rise).min(0.4 * top);
    b.cuboid(
        [-xp, yc - 0.7 * lh, zt - 0.26 * pw],
        [xp, yc - 0.04 * tt, zt + 0.26 * pw],
    );
    for s in [-1.0f32, 1.0] {
        let y1 = yc - 0.35 * lh;
        let y0 = (y1 - 0.7 * xp).max(0.5 * top);
        let (a, c) = ([s * xp, y0, zt], [0.35 * s * xp, y1, zt]);
        b.beam(a, c, [0.0, 0.0, 1.0], 0.17 * pw, 0.3 * pw);
    }
    if !rails {
        b.tone_since(f0, TIMBER);
        return Ok(());
    }
    // The rail's middle: from the newel to the landing, then level.
    let hh = (0.3 * pw).min(0.12 * rail_h);
    let yr = rail_h - (0.35 * pw).min(0.2 * rail_h) - 1.3 * hh;
    let (y0, y1) = (rise + yr, top + yr);
    let bw = 0.27 * pw;
    b.tone_since(f0, TIMBER);
    b.part(&["posts"], WOOD);
    for x in [-xp, xp] {
        let far = b.far;
        let mut stick = |z: f32, a: f32, c: f32| {
            if far {
                // Three-sided.
                let r = 1.2 * bw;
                let at = |y: f32| vec![[x - r, y, z + r], [x + r, y, z + r], [x, y, z - r]];
                b.loft(&[at(a), at(c)]);
            } else {
                b.post(&[([x, a, z], [bw, bw]), ([x, c, z], [bw, bw])]);
            }
        };
        let every = match n {
            0..=24 => 2,
            25..=40 => 4,
            _ => 7,
        } * if far { 2 } else { 1 };
        for i in (1..n - 1).step_by(every) {
            let z = hz - (i as f32 + 0.45) * run;
            let u = (z - zn) / (zf - zn);
            stick(z, (i + 1) as f32 * rise - 0.5 * tt, y0 + (y1 - y0) * u);
        }
        stick(0.5 * (zf + zt), top - 0.5 * tt, y1);
    }
    b.part(&["handrails"], WOOD_DARK);
    let f0 = b.face_mark();
    for x in [-xp, xp] {
        b.beam([x, y0, zn], [x, y1, zf], [0.0, 1.0, 0.0], hh, 0.36 * pw);
        b.beam(
            [x, y1, zf],
            [x, y1, zt],
            [0.0, 1.0, 0.0],
            0.98 * hh,
            0.35 * pw,
        );
    }
    b.tone_since(f0, TIMBER);
    Ok(())
}

/// Footbridge along x: planks across the deck following a parabolic arch,
/// two beams under it, four braced legs and, with `rails`, capped posts on
/// both sides with a bent handrail and a lower rail through them. Tags:
/// `planks`, `beams` (the braces too), `posts`, `handrails`.
pub(crate) fn bridge(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let [w, h, d] = size_of(AssetKind::Bridge, p);
    let rails = p.rails.unwrap_or(true);
    let arch = super::outdoor::arch_of(p)?;
    let (hx, hz) = (0.5 * w, 0.5 * d);
    let rail_h = if rails { (0.45 * h).min(0.9) } else { 0.0 };
    let deck = h - rail_h;
    let y_end = (1.0 - arch) * deck;
    let curve = |x: f32| {
        let u = x / hx;
        y_end + (deck - y_end) * (1.0 - u * u)
    };
    let slope = |x: f32| -2.0 * (deck - y_end) * x / (hx * hx);
    // Post intervals: even, so a post stands in the middle.
    let ni = (2 * ((w / 1.9).round() as u32).max(1)).min(10);
    let pw = (0.1 * d).min(0.16 * deck).min(0.2 * w / ni as f32);
    // No thicker than a post, so tilted ones stay inside the size.
    let tt = (0.06 * deck).min(0.08).min(pw);
    let bh = (0.18 * deck).min(0.25).min(1.2 * pw);
    let x_post = |j: u32| -(hx - 0.5 * pw) + j as f32 * (w - pw) / ni as f32;
    let z_post = hz - 0.5 * pw;
    let np = (2 * ((w / 0.5).round() as u32) + 1).clamp(3, 41);
    let s = (w - 2.0 * pw) / np as f32;
    b.part(&["planks"], WOOD);
    for i in 0..np {
        let x = -hx + pw + (i as f32 + 0.5) * s;
        let g = slope(x);
        let l = (1.0 + g * g).sqrt();
        let (t, nrm) = ([1.0 / l, g / l, 0.0], [-g / l, 1.0 / l, 0.0]);
        let c = [x - 0.5 * tt * nrm[0], curve(x) - 0.5 * tt * nrm[1], 0.0];
        b.obox(c, [t, nrm, [0.0, 0.0, 1.0]], [0.46 * s, 0.5 * tt, z_post]);
    }
    // A long bridge has many posts: fewer bends between them, sharp boxes.
    let long = ni > 4;
    // Where the beams and rails bend.
    let bends = |per: u32| -> Vec<f32> {
        let m = if arch > 0.0 { ni * per } else { 1 };
        (0..=m)
            .map(|i| x_post(0) + i as f32 * (w - pw) / m as f32)
            .collect()
    };
    let few = if ni < 4 && arch > 0.5 {
        3
    } else {
        4u32.div_ceil(ni)
    };
    b.part(&["beams"], WOOD_DARK);
    let f0 = b.face_mark();
    for z in [-z_post, z_post] {
        let far = b.far;
        // Bent under every plank's middle, so each one lies on it.
        let xs = if far || arch == 0.0 {
            bends(few)
        } else {
            let mids = (0..np).map(|i| -hx + pw + (i as f32 + 0.5) * s);
            let ends = [x_post(0), x_post(ni)];
            ends[..1]
                .iter()
                .copied()
                .chain(mids)
                .chain([ends[1]])
                .collect()
        };
        let secs: Vec<Vec<P3>> = xs
            .iter()
            .map(|&x| {
                let (y, q) = (curve(x) - 0.4 * tt, 0.36 * pw);
                if far {
                    // Three-sided, its flat top up in the planks.
                    return vec![[x, y, z - q], [x, y, z + q], [x, y - bh, z]];
                }
                vec![
                    [x, y, z - q],
                    [x, y, z + q],
                    [x, y - bh, z + q],
                    [x, y - bh, z - q],
                ]
            })
            .collect();
        b.loft(&secs);
        // A knee from each leg to the beam.
        for s in [-1.0f32, 1.0] {
            let (x0, x1) = (s * x_post(ni), s * (x_post(ni) - 0.8 * y_end.min(0.4 * hx)));
            let (y0, y1) = (0.3 * y_end, curve(x1) - tt - 0.5 * bh);
            b.beam(
                [x0, y0, z],
                [x1, y1, z],
                [0.0, 0.0, 1.0],
                0.24 * pw,
                0.24 * pw,
            );
        }
    }
    // A tie between the legs at each end.
    for x in [x_post(0), x_post(ni)] {
        let y = 0.3 * y_end;
        b.beam(
            [x, y, -z_post],
            [x, y, z_post],
            [0.0, 1.0, 0.0],
            0.3 * pw,
            0.26 * pw,
        );
    }
    b.tone_since(f0, TIMBER);
    let end_top = (y_end + rail_h).max(curve(x_post(0)) - 0.5 * tt);
    b.part(&["posts"], WOOD_DARK);
    let f0 = b.face_mark();
    if long {
        b.bevel = 0.0;
    }
    for z in [-z_post, z_post] {
        for j in 0..=ni {
            let x = x_post(j);
            let end = j == 0 || j == ni;
            if !rails {
                if end {
                    box_at(
                        b,
                        [x, 0.5 * end_top, z],
                        [0.5 * pw, 0.5 * end_top, 0.5 * pw],
                    );
                }
                continue;
            }
            let y0 = if end { 0.0 } else { curve(x) - tt - bh };
            let y1 = if end { end_top } else { curve(x) + rail_h };
            capped(b, x, z, y0, y1, pw);
        }
    }
    b.tone_since(f0, TIMBER);
    if !rails {
        return Ok(());
    }
    b.part(&["handrails"], WOOD);
    for z in [-z_post, z_post] {
        for (at, hh, hw) in [(0.8f32, 0.3f32, 0.4f32), (0.42, 0.24, 0.2)] {
            let (hh, hw) = ((hh * pw).min(0.08 * rail_h), hw * pw);
            let far = b.far;
            let secs: Vec<Vec<P3>> = bends(if far {
                few
            } else if long {
                2
            } else {
                3
            })
            .iter()
            .map(|&x| {
                let y = curve(x) + at * rail_h;
                let ring: &[[f32; 2]] = if far {
                    &[[1.0, -1.0], [-1.0, -1.0], [-1.0, 1.0], [1.0, 1.0]]
                } else {
                    &[
                        [1.0, -0.5],
                        [0.6, -1.0],
                        [-0.6, -1.0],
                        [-1.0, -0.5],
                        [-1.0, 0.5],
                        [-0.6, 1.0],
                        [0.6, 1.0],
                        [1.0, 0.5],
                    ]
                };
                ring.iter()
                    .map(|q| [x, y + hh * q[1], z + hw * q[0]])
                    .collect()
            })
            .collect();
            b.loft(&secs);
        }
    }
    Ok(())
}

/// Potion bottle: a round glass body with a neck and a collar
/// (`bottle_glass` is see-through), the liquid filling it to the glass up to
/// `fill` of the body, and a stubby cork. Tags: `bottle`, `liquid`, `cork`.
pub(crate) fn potion_bottle(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let [w, h, d] = size_of(AssetKind::PotionBottle, p);
    let fill = super::items::fill_of(p)?;
    let seg = p.segments.unwrap_or(DEF_SEGMENTS);
    let (sx, sz) = (0.5 * w, 0.5 * d);
    // [radius (1 = widest), height share].
    const BODY: [[f32; 2]; 12] = [
        [0.5, 0.0],
        [0.72, 0.012],
        [0.88, 0.05],
        [0.97, 0.12],
        [1.0, 0.2],
        [0.985, 0.28],
        [0.93, 0.36],
        [0.82, 0.435],
        [0.67, 0.5],
        [0.51, 0.55],
        [0.38, 0.59],
        [0.32, 0.63],
    ];
    const NECK: [[f32; 2]; 2] = [[0.3, 0.68], [0.3, 0.85]];
    let prof: Vec<[f32; 2]> = BODY.iter().chain(&NECK).map(|q| [q[0], q[1] * h]).collect();
    let rich = b.textured;
    let look = |t, flat| if rich { t } else { flat };
    b.part(&["bottle"], look(CLEAR_GLASS, BOTTLE_GLASS_FLAT));
    b.lathe(&prof, seg, false, 0.0, 0.0, sx, sz);
    if fill > 0.0 {
        // The body just inside the glass, cut at the level, where the
        // surface creeps up the wall.
        let inner = BODY.map(|q| [0.95 * q[0], (0.014 + 0.976 * q[1]) * h]);
        let (y0, y1) = (inner[0][1], inner[10][1]);
        let level = y0 + fill * (y1 - y0);
        let mut liq: Vec<[f32; 2]> = Vec::new();
        for q in inner.windows(2) {
            liq.push(q[0]);
            if q[1][1] >= level {
                let t = (level - q[0][1]) / (q[1][1] - q[0][1]);
                liq.push([q[0][0] + (q[1][0] - q[0][0]) * t, level]);
                break;
            }
        }
        let r = liq[liq.len() - 1][0];
        let dip = 0.25 * (level - y0).min(0.05 * h);
        liq.extend([[0.93 * r, level - 0.7 * dip], [0.78 * r, level - dip]]);
        b.part(&["liquid"], look(DEEP_POTION, POTION_FLAT));
        let m = b.mark();
        // (Behind the glass 48 steps look round.)
        b.lathe(&liq, seg.min(48), false, 0.0, 0.0, sx, sz);
        // Deeper towards the bottom, bright at the rim.
        b.shade_since(m, |q| {
            let t = (q[1] - y0) / (level - y0);
            0.35 + 0.65 * t * t
        });
    }
    // A cord around the neck up to the collar: five turns, tagged with the
    // bottle.
    b.part(&["bottle"], LEATHER);
    let turn: Vec<[f32; 2]> = (0..5)
        .flat_map(|i| {
            let y = |k: f32| (0.655 + 0.028 * (i as f32 + k)) * h;
            [[0.31, y(0.0)], [0.36, y(0.28)], [0.36, y(0.72)]]
        })
        .chain([[0.31, 0.795 * h], [0.283, 0.79 * h], [0.283, 0.66 * h]])
        .collect();
    b.lathe(&turn, seg.min(20), true, 0.0, 0.0, sx, sz);
    // A collar around the mouth.
    b.part(&["bottle"], BRASS);
    let collar = [
        [0.285, 0.8],
        [0.36, 0.79],
        [0.4, 0.8],
        [0.4, 0.845],
        [0.36, 0.86],
        [0.285, 0.855],
    ];
    b.lathe(
        &collar.map(|q| [q[0], q[1] * h]),
        seg.min(32),
        true,
        0.0,
        0.0,
        sx,
        sz,
    );
    b.part(&["cork"], CORK);
    let cork = [
        // Down past the cord: the neck is stopped, not hollow.
        [0.27, 0.645],
        [0.27, 0.84],
        [0.315, 0.862],
        [0.325, 0.89],
        [0.33, 0.95],
        [0.32, 0.985],
        [0.28, 1.0],
    ];
    b.lathe(
        &cork.map(|q| [q[0], q[1] * h]),
        seg.min(32),
        false,
        0.0,
        0.0,
        sx,
        sz,
    );
    Ok(())
}

/// Sword standing on its pommel, blade up (+Y), flat facing +Z: a broad
/// blade with bright ground edges and a dark groove, a brass cross guard
/// spanning the size's width and depth, a leather grip and a wheel pommel.
/// Tags: `blade`, `guard`, `grip`, `pommel`.
pub(crate) fn sword(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let [w, h, d] = size_of(AssetKind::Sword, p);
    let seg = p.segments.unwrap_or(DEF_SEGMENTS);
    let (hx, hz) = (0.5 * w, 0.5 * d);
    let pr = (0.17 * w).min(0.044 * h);
    let pt = (0.42 * d).min(0.7 * pr);
    b.part(&["pommel"], BRASS);
    let m = b.mark();
    let wheel = [
        [0.4, -1.0],
        [0.52, -0.72],
        [0.84, -0.66],
        [1.0, -0.3],
        [1.0, 0.3],
        [0.84, 0.66],
        [0.52, 0.72],
        [0.4, 1.0],
    ];
    b.lathe(
        &wheel.map(|q| [q[0] * pr, q[1] * pt]),
        seg,
        false,
        0.0,
        0.0,
        1.0,
        1.0,
    );
    b.map_from(m, |q| [q[0], pr - q[2], q[1]]);
    let (g0, gh) = (0.245 * h, 0.05 * h);
    let gr = (0.4 * d).min(0.09 * w).min(0.03 * h);
    let f0 = b.face_mark();
    sword_grip(b, gr, 1.8 * pr, g0 + 0.4 * gh, seg);
    b.tone_since(f0, 0.75);
    guard(b, [hx, hz], g0 + 0.5 * gh, gh);
    // The blade, in columns: ground edge, flat, wall of the groove, groove.
    let (bw, bt) = (0.19 * w, 0.32 * d);
    let y0 = g0 + 0.5 * gh;
    // The collar the blade sits in.
    let hex = [
        [1.12, 0.0],
        [0.72, 1.4],
        [-0.72, 1.4],
        [-1.12, 0.0],
        [-0.72, -1.4],
        [0.72, -1.4f32],
    ];
    let collar = [(0.0, 1.0), (0.032, 1.0), (0.04, 0.9f32)].map(|(y, k)| {
        hex.map(|q| [k * q[0] * bw, y0 + y * h, k * q[1] * bt])
            .to_vec()
    });
    b.loft(&collar);
    let tip = (3.4 * bw).min(0.25 * (h - y0));
    let y1 = h - tip;
    let ring = |y: f32, k: f32, groove: f32| {
        let g = 1.0 - 0.5 * groove;
        let half = [
            [1.0, 0.0],
            [0.64, 0.62],
            [0.32, 1.0],
            [0.17, g],
            [-0.17, g],
            [-0.32, 1.0],
            [-0.64, 0.62f32],
        ];
        let at = move |s: f32| half.map(|q| [s * q[0] * k * bw, y, s * q[1] * k * bt]);
        [at(1.0), at(-1.0)].concat()
    };
    let up = |t: f32| y0 + t * (y1 - y0);
    let rings = [
        ring(y0, 1.0, 1.0),
        ring(up(0.66), 0.92, 1.0),
        ring(up(0.76), 0.91, 0.0),
        ring(y1, 0.85, 0.0),
        ring(y1 + 0.6 * tip, 0.5, 0.0),
    ];
    let (n, last) = (14u32, 4 * 14u32);
    let mut pts = rings.concat();
    pts.push([0.0, h, 0.0]);
    let mut faces: Vec<Vec<u32>> = vec![(0..n).rev().collect()];
    for i in 0..n {
        let j = (i + 1) % n;
        for r in (0..last).step_by(n as usize) {
            faces.push(vec![r + i, r + j, r + n + j, r + n + i]);
        }
        faces.push(vec![last + i, last + j, last + n]);
    }
    let refs: Vec<&[u32]> = faces.iter().map(|f| f.as_slice()).collect();
    b.part(&["blade"], if b.textured { BLADE } else { METAL });
    let f0 = b.face_mark();
    b.solid(&pts, &refs);
    b.turn_uvs(f0..b.face_mark());
    // Face 0 is the bottom, then five faces a column.
    let column = |f: usize| if f == 0 { 7 } else { (f - 1) / 5 };
    b.group_normals(f0, |f| Some(if f == 0 { 99 } else { column(f) }));
    let tones = [1.0, 0.62, 0.5, 0.4, 0.5, 0.62, 1.0];
    b.tone_by(f0, |f| tones[column(f) % 7]);
    Ok(())
}

/// A cast cross guard about `yg`: a rounded block in the middle, two round
/// arms bending towards the point, a knob at the end of each.
fn guard(b: &mut Builder, [hx, hz]: [f32; 2], yg: f32, gh: f32) {
    // From an end to the middle: [x, half height, half depth].
    const HALF: [[f32; 3]; 10] = [
        [1.0, 0.24, 0.38],
        [0.98, 0.4, 0.64],
        [0.93, 0.5, 0.8],
        [0.87, 0.47, 0.75],
        [0.82, 0.3, 0.48],
        [0.79, 0.25, 0.4],
        [0.5, 0.29, 0.47],
        [0.25, 0.36, 0.58],
        [0.235, 0.5, 0.92],
        [0.2, 0.54, 1.0],
    ];
    const N: usize = 12;
    let half = HALF.len();
    let secs: Vec<Vec<P3>> = (0..2 * half)
        .map(|i| {
            let (s, j) = if i < half {
                (-1.0, i)
            } else {
                (1.0, 2 * half - 1 - i)
            };
            let [x, a, c] = HALF[j];
            let y = yg + 0.55 * gh * x * x;
            (0..N)
                .map(|k| {
                    let (si, co) = sincos(TAU * k as f32 / N as f32);
                    // The block is squarer than the arms.
                    let sq = |v: f32| {
                        if j < half - 2 {
                            v
                        } else {
                            v * (1.45 - 0.45 * v * v)
                        }
                    };
                    [s * x * hx, y - sq(co) * a * gh, sq(si) * c * hz]
                })
                .collect()
        })
        .collect();
    b.part(&["guard"], BRASS);
    let f0 = b.face_mark();
    b.loft(&secs);
    b.group_normals(f0, |f| {
        Some(match f / N {
            // The two ends.
            i if i >= 2 * half - 1 => 90 + f,
            // Knob, arm, step up to the block, block, and back.
            0..=4 => 0,
            5 | 6 => 1,
            7 => 2,
            8..=10 => 3,
            11 => 4,
            12 | 13 => 5,
            _ => 6,
        })
    });
}

/// Half an axe head along x, from the middle of the eye at `x0` to the
/// cutting edge at `x1`: a thick eye, hollow cheeks and a broad ground
/// bevel to a curved edge. `y(u)` gives the bottom and top at share `u`.
fn head(b: &mut Builder, x0: f32, x1: f32, t: f32, y: impl Fn(f32) -> (f32, f32)) {
    // Even: the middle of the edge reaches `x1`.
    let rows = 14usize;
    let secs: Vec<Vec<P3>> = [
        (0.0f32, 0.8f32),
        (0.04, 1.0),
        (0.2, 1.0),
        // A line cut behind the eye.
        (0.212, 0.88),
        (0.232, 0.88),
        (0.244, 0.96),
        (0.3, 0.68),
        (0.42, 0.52),
        (0.6, 0.45),
        // A line cut along the bevel.
        (0.655, 0.435),
        (0.667, 0.36),
        (0.69, 0.36),
        (0.702, 0.425),
        (0.76, 0.42),
        (0.95, 0.14),
        (1.0, 0.05),
    ]
    .iter()
    .map(|&(u, thick)| {
        let (lo, hi) = y(u);
        let at = |i: usize, s: f32| {
            // The first and last rows are the chamfer along the outline.
            let v = match i {
                0 => 0.0,
                i if i == rows => 1.0,
                i => 0.05 + 0.9 * (i - 1) as f32 / (rows - 2) as f32,
            };
            let q = 2.0 * v - 1.0;
            let x = x0 + (x1 - x0) * (u - 0.17 * q * q * u * u);
            let k = if i == 0 || i == rows { 0.55 } else { 1.0 };
            [x, lo + (hi - lo) * v, s * k * thick * t]
        };
        let front = (0..=rows).map(|i| at(i, 1.0));
        front.chain((0..=rows).rev().map(|i| at(i, -1.0))).collect()
    })
    .collect();
    let n = 2 * (rows + 1);
    b.part(&["head"], if b.textured { BLADE } else { METAL });
    let (v0, f0) = (b.mark(), b.face_mark());
    b.loft(&secs);
    b.box_uvs(f0..b.face_mark());
    // The hollow of the cheek is the darkest.
    b.shade_since(v0, |q| {
        let u = (q[0] - x0) / (x1 - x0);
        1.0 - 0.3 * (1.0 - ((u - 0.45) / 0.3).abs()).max(0.0)
    });
    let bands = secs.len() - 1;
    let edge = |f: usize| f < n * bands && f / n >= bands - 2;
    b.tone_by(f0, |f| match f % n {
        _ if edge(f) => [0.8, 1.0][f / n + 2 - bands],
        _ if matches!(f / n, 2..=4 | 9..=11) => 0.24,
        // The outline catches the light, the cheeks are dark from the forge.
        i if f < n * bands && (i == 0 || i == rows - 1 || i == rows + 1 || i == n - 2) => 0.7,
        // The eye is worn brighter than the cheek.
        _ if f / n < 2 => 0.56,
        _ => 0.42,
    });
    b.group_normals(f0, |f| {
        if f >= n * bands {
            return Some(90 + f);
        }
        let side = match f % n {
            i if i == rows => 1,
            i if i == n - 1 => 3,
            i if i < rows => 0,
            _ => 2,
        };
        Some(side + if edge(f) { 4 } else { 0 })
    });
}

/// Axe standing on its handle, head at the top: a single head (butt at
/// -X, edge at +X, the handle near the butt) or a `double` one (an edge on
/// each side, the handle in the middle). Tags: `handle`, `head`.
pub(crate) fn axe(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let [w, h, d] = size_of(AssetKind::Axe, p);
    let double = p.double.unwrap_or(false);
    let (hx, hz) = (0.5 * w, 0.5 * d);
    let t = (0.17 * w).min(0.066 * h).min(0.9 * d);
    let hzh = (0.45 * t).min(0.42 * d);
    let he = (0.2 * h).min(0.9 * w);
    let hb = (0.33 * h).min(1.2 * w).max(he);
    let xh = if double { 0.0 } else { -hx + 0.85 * t };
    let f0 = b.face_mark();
    let wedge = if b.textured { BLADE } else { METAL };
    axe_handle(b, [xh, t, hzh, h, he], double, wedge);
    b.tone_since(f0, 0.85);
    // Level by the eye, where it reaches down the handle, flaring to `hb`
    // high at the edge.
    let y = |u: f32| {
        let k = ((u - 0.22) / 0.78).max(0.0);
        let k = k * k * (3.0 - 2.0 * k);
        let lug = ((0.31 - u) / 0.08).clamp(0.0, 1.0);
        (
            h - (0.95 + 0.17 * lug) * he - (hb - 0.95 * he) * k,
            h - 0.14 * he * (1.0 - k),
        )
    };
    if double {
        head(b, -0.004 * hx, -hx, 0.92 * hz, y);
        head(b, 0.004 * hx, hx, 0.91 * hz, y);
    } else {
        head(b, -hx, hx, 0.92 * hz, y);
    }
    // A brass pin through the eye and the handle.
    b.part(&["head"], BRASS);
    let m = b.mark();
    let r = 0.24 * t;
    let pin = [
        [0.6 * r, -hz],
        [r, -0.95 * hz],
        [r, 0.95 * hz],
        [0.6 * r, hz],
    ];
    b.lathe(&pin, 12, false, 0.0, 0.0, 1.0, 1.0);
    b.map_from(m, |q| [xh + q[0], h - 0.55 * he - q[2], q[1]]);
    Ok(())
}

/// Hand lantern: a dark iron foot and roof with four corner bars, glass
/// between them, a candle with a glowing flame inside, and a brass carrying
/// ring that turns on two pivots. Tags: `frame`, `panes`, `candle`, `flame`,
/// `handle`.
pub(crate) fn lantern(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let size = size_of(AssetKind::Lantern, p);
    let (vm, fm) = (b.mark(), b.face_mark());
    // Built 1 wide and deep, 1.8 high, then scaled.
    b.bevel = 0.02;
    let far = b.far;
    let sq = |q: &(f32, f32)| ([0.0, q.0, 0.0], [q.1, q.1]);
    let foot = [
        (0.0, 0.5),
        (0.06, 0.5),
        (0.085, 0.46),
        (0.12, 0.46),
        (0.15, 0.41),
    ];
    let roof = [
        (1.02, 0.41),
        (1.045, 0.5),
        (1.095, 0.5),
        (1.19, 0.33),
        (1.29, 0.21),
        (1.32, 0.19),
        (1.4, 0.19),
        (1.415, 0.205),
        (1.45, 0.205),
        (1.5, 0.1),
    ];
    // How light each band is: the lips catch the light.
    let tones = [1.0, 1.0, 0.72, 0.8, 0.7, 0.6, 0.9, 1.0, 0.85];
    b.part(&["frame"], DARK_IRON);
    // Their cut corners are part of the outline, far too.
    let some = |all: &[(f32, f32)], keep: &[usize]| -> Vec<(P3, [f32; 2])> {
        if far {
            keep.iter().map(|&i| sq(&all[i])).collect()
        } else {
            all.iter().map(sq).collect()
        }
    };
    b.post_cut(&some(&foot, &[0, 1, 4]), false);
    let f0 = b.face_mark();
    b.post_cut(&some(&roof, &[0, 2, 4, 8]), false);
    if !far {
        b.tone_by(f0, |f| *tones.get(f / 8).unwrap_or(&0.8));
    }
    for (x, z) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
        let (x, z) = (0.36 * x, 0.36 * z);
        let k = [0.05, 0.05];
        b.post(&[([x, 0.11, z], k), ([x, 1.04, z], k)]);
    }
    // One bar across the middle of each side.
    for s in [-1.0f32, 1.0] {
        let z = 0.365 * s;
        b.cuboid([-0.36, 0.56, z - 0.022], [0.36, 0.605, z + 0.022]);
        b.cuboid([z - 0.021, 0.561, -0.36], [z + 0.021, 0.604, 0.36]);
    }
    b.part(&["panes"], LANTERN_GLASS);
    let bevel = std::mem::take(&mut b.bevel);
    b.cuboid([-0.35, 0.12, -0.35], [0.35, 1.03, 0.35]);
    b.bevel = bevel;
    // The candle has a pool of wax under the flame.
    let wax = [
        [0.16, 0.13],
        [0.155, 0.5],
        [0.14, 0.53],
        [0.115, 0.53],
        [0.08, 0.5f32],
    ];
    let flame = [
        [0.03, 0.5],
        [0.075, 0.55],
        [0.1, 0.62],
        [0.095, 0.69],
        [0.065, 0.78],
        [0.03, 0.87],
        [0.006, 0.94f32],
    ];
    let mut round = |tag, mat, all: &[[f32; 2]], keep: &[usize], n: u32| {
        b.part(&[tag], mat);
        if far {
            let few: Vec<[f32; 2]> = keep.iter().map(|&i| all[i]).collect();
            b.lathe(&few, 5, false, 0.0, 0.0, 1.0, 1.0);
        } else {
            b.lathe(all, n, false, 0.0, 0.0, 1.0, 1.0);
        }
    };
    round("candle", CANVAS, &wax, &[0, 1], 20);
    round("flame", FLAME, &flame, &[0, 2, 6], 14);
    b.part(&["handle"], BRASS);
    let m = if far { 6 } else { 20 };
    let ring = arc([0.0, 1.45, 0.0], [0.25, 0.32], -0.25, PI + 0.25, m);
    let (r, n) = if far { (0.038, 3) } else { (0.032, 10) };
    b.tube(&ring, &vec![r; m + 1], n, [0.0, 0.0, 1.0]);
    if !far {
        for s in [-1.0f32, 1.0] {
            // A pivot on each side, turned to lie along x.
            let v0 = b.mark();
            let knob = [[0.055, 0.17], [0.055, 0.275], [0.04, 0.3], [0.015, 0.31]];
            b.lathe(&knob, 12, false, 0.0, 0.0, 1.0, 1.0);
            let y = ring[0][1];
            b.map_from(v0, |q| [s * q[1], y - s * q[0], q[2]]);
        }
    }
    b.fill_box_since(vm, fm, size);
    let k = size[1] / 1.8;
    b.scale_uvs(fm..b.face_mark(), [k, k]);
    Ok(())
}

/// A boulder, or a pile of `pieces` stones: solids cut by random planes, with
/// a worn bevel along every edge. Tag: `rocks`.
pub(crate) fn rock(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let size = size_of(AssetKind::Rock, p);
    let n = super::nature::pieces_of(p)?;
    let mut rng = Rng::new(seed_of(p), 0x726f_636b);
    let (vm, fm) = (b.mark(), b.face_mark());
    b.part(&["rocks"], ROCK);
    // Per face: how light a worn edge it is, 0 for the broad ones.
    let mut worn = Vec::new();
    cut_stone(b, &mut rng, [0.0; 3], 0.5, -0.3, &mut worn);
    let turn = rng.range(0.0, TAU);
    for i in 1..n {
        let a = turn + TAU * (i - 1) as f32 / (n - 1) as f32 + rng.range(-0.4, 0.4);
        let r = rng.range(0.18, 0.3);
        let d = 0.45 + 0.6 * r;
        let (s, co) = sincos(a);
        cut_stone(
            b,
            &mut rng,
            [d * s, -0.3 + 0.55 * r, d * co],
            r,
            -0.3,
            &mut worn,
        );
    }
    b.fill_box_since(vm, fm, size);
    b.facet_uvs(fm..b.face_mark());
    b.group_normals(fm, |f| (worn[f] == 0.0).then_some(f));
    // Narrow worn edges are the lightest, and no two sides are quite alike.
    b.tone_by(fm, |f| {
        let k = f as f32 * 0.618_034;
        if worn[f] == 0.0 {
            0.58 + 0.32 * (k - k.floor())
        } else {
            worn[f]
        }
    });
    // Lighter on top, darker in the hollows below.
    b.shade_since(vm, |q| 0.52 + 0.48 * (q[1] / size[1]).sqrt());
    Ok(())
}

type D3 = [f64; 3];

/// The triangles a good stone has: enough for worn edges, and near its far
/// version's.
const DETAIL: std::ops::Range<usize> = 304..326;
const TRIES: usize = 16;

/// Adds the stone about `c` with radius `r`, flat where it stands at the
/// height `floor`; pushes to `worn` what its faces are. Of its tries it is
/// the one with enough detail and the least plain sides.
fn cut_stone(b: &mut Builder, rng: &mut Rng, c: P3, r: f32, floor: f32, worn: &mut Vec<f32>) {
    let ground = (c[1] - floor) / r;
    let mut best: Option<((bool, f32), Stone)> = None;
    for _ in 0..TRIES {
        let Some(s) = cut_once(rng, ground) else {
            continue;
        };
        let rank = (!DETAIL.contains(&s.triangles()), s.widest());
        if best.as_ref().is_none_or(|b| rank < b.0) {
            best = Some((rank, s));
        }
    }
    let Some((_, s)) = best else {
        let f0 = b.face_mark();
        stone(b, rng, c, r, floor);
        worn.extend((f0..b.face_mark()).map(|_| 0.0));
        return;
    };
    let pts: Vec<P3> = s
        .pts
        .iter()
        .map(|q| [0, 1, 2].map(|k| c[k] + r * q[k]))
        .collect();
    let refs: Vec<&[u32]> = s.faces.iter().map(|f| f.as_slice()).collect();
    b.solid(&pts, &refs);
    worn.extend(&s.worn);
}

/// A stone of radius 1 about the origin that stands at `-ground`.
fn cut_once(rng: &mut Rng, ground: f32) -> Option<Stone> {
    // Evenly spread directions, shaken, none leaning under the stone: it is
    // widest at the ground, which is the last of these planes.
    let mut planes: Vec<(P3, f32)> = Vec::new();
    for i in 0..20 {
        let y = 1.0 - 2.0 * (i as f32 + 0.5) / 20.0;
        let (s, co) = sincos(2.399_963 * i as f32 + rng.range(-0.45, 0.45));
        let q = (1.0 - y * y).sqrt();
        let y = (y + rng.range(-0.2, 0.2)).max(0.08 * q);
        planes.push((norm([q * s, y, q * co]), rng.range(0.76, 0.95)));
    }
    planes.push(([0.0, -1.0, 0.0], ground));
    break_sides(&mut planes, rng);
    // Chips off the corners that stick out.
    let (pts, ..) = inside(&planes, 1e-6);
    for _ in 0..34 {
        let (s, co) = sincos(rng.range(0.0, TAU));
        let y = rng.range(0.0, 0.9);
        let q = (1.0 - y * y).sqrt();
        let n = [q * s, y, q * co];
        let far = pts.iter().fold(0.0f32, |a, &p| a.max(dot(n, p)));
        planes.push((n, far - rng.range(0.03, 0.14)));
    }
    bevelled(&mut planes, ground, rng)
}

/// Breaks the widest sides of the solid inside `planes` in two, across
/// their longest reach, until none looks sawn off.
fn break_sides(planes: &mut Vec<(P3, f32)>, rng: &mut Rng) {
    for _ in 0..10 {
        let (pts, faces, sides) = inside(planes, 1e-6);
        let at = |v: u32| pts[v as usize];
        let mut widest = (0.17, 0);
        for (k, f) in faces.iter().enumerate() {
            let n = vector_area(&pts, f);
            let area = dot(n, n).sqrt();
            // Not the one it stands on.
            if area > widest.0 && planes[sides[k]].0[1] > -0.5 {
                widest = (area, k + 1);
            }
        }
        if widest.1 == 0 {
            return;
        }
        let f = &faces[widest.1 - 1];
        let n = planes[sides[widest.1 - 1]].0;
        let mut long = (0.0, [0.0f32; 3]);
        for (i, &v) in f.iter().enumerate() {
            for &q in &f[i + 1..] {
                let e = sub(at(q), at(v));
                if dot(e, e) > long.0 {
                    long = (dot(e, e), e);
                }
            }
        }
        let mid = [0, 1, 2].map(|k| f.iter().map(|&v| at(v)[k]).sum::<f32>() / f.len() as f32);
        let turn = if rng.unit() < 0.5 { -1.0 } else { 1.0 };
        let (reach, lean) = (long.0.sqrt(), turn * rng.range(0.3, 0.6));
        let t = norm(long.1);
        let mut m = [0, 1, 2].map(|k| n[k] + lean * t[k]);
        m[1] = m[1].max(0.08 * (m[0] * m[0] + m[2] * m[2]).sqrt());
        let m = norm(m);
        let off = rng.range(-0.15, 0.15) * reach;
        let c = [0, 1, 2].map(|k| mid[k] + off * t[k]);
        planes.push((m, dot(m, c)));
    }
}

type Cut = (Vec<P3>, Vec<Vec<u32>>, Vec<usize>);

/// A stone's points, its faces, and how light a worn edge each face is (0
/// for a broad side).
struct Stone {
    pts: Vec<P3>,
    faces: Vec<Vec<u32>>,
    worn: Vec<f32>,
}

impl Stone {
    fn triangles(&self) -> usize {
        self.faces.iter().map(|f| f.len() - 2).sum()
    }

    /// The area of its widest side but the one it stands on.
    fn widest(&self) -> f32 {
        let area = |f: &Vec<u32>| {
            let n = vector_area(&self.pts, f);
            if n[1] < -0.5 * dot(n, n).sqrt() {
                0.0
            } else {
                dot(n, n).sqrt()
            }
        };
        self.faces.iter().map(area).fold(0.0, f32::max)
    }
}

/// The area of the flat face `f`, along its normal.
fn vector_area(pts: &[P3], f: &[u32]) -> P3 {
    let at = |k: usize| sub(pts[f[k] as usize], pts[f[0] as usize]);
    (1..f.len() - 1).fold([0.0; 3], |n, t| {
        let x = cross(at(t), at(t + 1));
        [0, 1, 2].map(|k| n[k] + 0.5 * x[k])
    })
}

/// The solid inside `planes` with its edges cut off (their planes are added
/// to `planes`), some narrow, a few broad. `None` when
/// something in it is too small to stand rounding.
fn bevelled(planes: &mut Vec<(P3, f32)>, ground: f32, rng: &mut Rng) -> Option<Stone> {
    let mut tones = vec![0.0; planes.len()];
    const GROUND: P3 = [0.0, -1.0, 0.0];
    let (pts, faces, sides) = inside(planes, 1e-6);
    let mut side = std::collections::HashMap::new();
    for (f, &i) in faces.iter().zip(&sides) {
        for (k, &v) in f.iter().enumerate() {
            side.insert((v, f[(k + 1) % f.len()]), i);
        }
    }
    for (f, &i) in faces.iter().zip(&sides) {
        for (k, &v) in f.iter().enumerate() {
            let Some(&j) = side.get(&(f[(k + 1) % f.len()], v)) else {
                continue;
            };
            let (a, c) = (planes[i].0, planes[j].0);
            let m = norm([0, 1, 2].map(|k| a[k] + c[k]));
            // Half the angle between the two sides.
            let co = dot(a, m);
            if i < j && co < 0.985 {
                let e = rng.unit();
                // The foot stays sharp.
                let e = if a == GROUND || c == GROUND {
                    0.0
                } else {
                    e * e
                };
                let depth = (0.01 + 0.07 * e) * (1.0 - co * co).sqrt() / co;
                tones.push(0.95 - 0.13 * e);
                planes.push((m, dot(m, pts[v as usize]) - depth));
            }
        }
    }
    let (mut pts, faces, sides) = inside(planes, 0.02);
    // The ground stays flat.
    for (f, &i) in faces.iter().zip(&sides) {
        if planes[i].0 == GROUND {
            for &v in f {
                pts[v as usize][1] = -ground;
            }
        }
    }
    sound(&pts, &faces).then(|| Stone {
        worn: sides.iter().map(|&i| tones[i]).collect(),
        pts,
        faces,
    })
}

/// The convex solid inside `planes` (`n . p <= w`): every plane's polygon,
/// cut by all the others, points closer than `weld` made one.
fn inside(planes: &[(P3, f32)], weld: f64) -> Cut {
    let wide = |p: P3| p.map(f64::from);
    let dot = |a: D3, b: D3| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let mut pts: Vec<D3> = Vec::new();
    let (mut faces, mut sides) = (Vec::new(), Vec::new());
    for (i, &(n, w)) in planes.iter().enumerate() {
        let level = if n[1].abs() > 0.7 {
            [0.0, 0.0, 1.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let u = norm(cross(level, n));
        let v = cross(n, u);
        let mut poly: Vec<D3> = [[-4.0f32, -4.0f32], [4.0, -4.0], [4.0, 4.0], [-4.0, 4.0]]
            .iter()
            .map(|q| wide([0, 1, 2].map(|k| n[k] * w + q[0] * u[k] + q[1] * v[k])))
            .collect();
        for (j, &(m, z)) in planes.iter().enumerate() {
            if j == i {
                continue;
            }
            let over = |p: D3| dot(p, wide(m)) - f64::from(z);
            let mut cut = Vec::new();
            for k in 0..poly.len() {
                let (a, c) = (poly[k], poly[(k + 1) % poly.len()]);
                let (da, dc) = (over(a), over(c));
                if da <= 0.0 {
                    cut.push(a);
                }
                if da * dc < 0.0 {
                    let t = da / (da - dc);
                    cut.push([0, 1, 2].map(|k| a[k] + t * (c[k] - a[k])));
                }
            }
            poly = cut;
        }
        let mut f: Vec<u32> = Vec::new();
        for p in poly {
            let near =
                |q: &D3| (0..3).map(|k| (p[k] - q[k]) * (p[k] - q[k])).sum::<f64>() < weld * weld;
            let id = pts.iter().position(near).unwrap_or_else(|| {
                pts.push(p);
                pts.len() - 1
            }) as u32;
            if f.last() != Some(&id) {
                f.push(id);
            }
        }
        while f.len() > 1 && f.first() == f.last() {
            f.pop();
        }
        if f.len() >= 3 {
            faces.push(f);
            sides.push(i);
        }
    }
    (
        pts.iter().map(|p| p.map(|x| x as f32)).collect(),
        faces,
        sides,
    )
}

/// Whether `faces` close one round solid whose faces all look outward and
/// are thicker than rounding could undo.
fn sound(pts: &[P3], faces: &[Vec<u32>]) -> bool {
    let mut edges = std::collections::HashSet::new();
    let mut used = std::collections::HashSet::new();
    for f in faces {
        for (k, &v) in f.iter().enumerate() {
            used.insert(v);
            if !edges.insert((v, f[(k + 1) % f.len()])) {
                return false;
            }
        }
    }
    if used.len() + faces.len() != edges.len() / 2 + 2
        || edges.iter().any(|&(a, c)| !edges.contains(&(c, a)))
    {
        return false;
    }
    // About a corner's mean, which is inside.
    let mean = |ids: &mut dyn Iterator<Item = u32>| {
        let (mut m, mut n) = ([0.0f32; 3], 0.0);
        for v in ids {
            m = [0, 1, 2].map(|k| m[k] + pts[v as usize][k]);
            n += 1.0;
        }
        m.map(|x| x / n)
    };
    let c = mean(&mut faces.iter().flatten().copied());
    faces.iter().all(|f| {
        let (mut n, mut long) = ([0.0f32; 3], 0.0f32);
        let o = pts[f[0] as usize];
        for (k, &v) in f.iter().enumerate() {
            let (a, e) = (
                sub(pts[v as usize], o),
                sub(pts[f[(k + 1) % f.len()] as usize], o),
            );
            let (x, s) = (cross(a, e), sub(e, a));
            n = [0, 1, 2].map(|k| n[k] + x[k]);
            long = long.max(dot(s, s).sqrt());
        }
        let area = dot(n, n).sqrt();
        area > 0.01 * long && dot(sub(mean(&mut f.iter().copied()), c), n) > 0.03 * area
    })
}
