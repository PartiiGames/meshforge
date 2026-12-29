//! The props that look different since 0.8.0: staircase, bridge, potion
//! bottle, sword, axe, rock and lantern. Their looks of 0.7.0 stay in [`super::items`],
//! [`super::outdoor`], [`super::nature`] and [`super::props`], for [`super::asset_070`].

use super::boulder::boulder;
use super::build::{norm, sincos};
use super::buildings::STONE;
use super::containers::{METAL, WOOD_DARK};
use super::furniture::WOOD;
use super::items::{
    axe_handle, sword_grip, BOTTLE_GLASS, BOTTLE_GLASS_FLAT, CORK, LEATHER, POTION, POTION_FLAT,
    STEEL,
};
use super::nature::{seed_of, Rng};
use super::props::{arc, CANVAS, FLAME, LANTERN_GLASS};
use super::{size_of, AssetKind, AssetMaterial, AssetParams, Builder, DEF_SEGMENTS};
use crate::ops::{noise3, ShapeError};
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
    color: [0.46, 0.44, 0.41, 1.0],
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

/// Wooden stairs up to a landing on four stout legs: treads between two
/// stringers, and with `rails` newels, a baluster on every tread and
/// handrails on both sides. Tags: `treads` (the landing's boards too),
/// `stringers`, `posts` (legs, balusters and braces too), `handrails`.
pub(crate) fn staircase(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let [w, h, d] = size_of(AssetKind::Staircase, p);
    let rails = p.rails.unwrap_or(true);
    let rail_h = if rails { (0.3 * h).min(0.9) } else { 0.0 };
    let top = h - rail_h;
    let n = super::outdoor::steps_of(p, top)?;
    let (hx, hz) = (0.5 * w, 0.5 * d);
    // The landing takes the place of the last tread and three more.
    let (rise, run) = (top / n as f32, d / (n + 3) as f32);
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
    let mut prof = vec![[front, 0.0], [front, rise + m]];
    let zc = hz - (yc - rise - m) / k;
    if zc > zf + 0.01 * run {
        prof.extend([[zc, yc], [zf, yc]]);
    } else {
        // Thick posts beside short treads: the slope ends at the landing's.
        prof.push([zf, (rise + m + k * (hz - zf)).min(yc)]);
    }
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
    let zn = hz - 0.5 * pw;
    // The legs go on as the landing's newels, thicker than those below.
    let lw = (1.35 * pw).min(0.45 * w).min(0.5 * (zf - zt) + 0.7 * pw);
    let legs = [zf + 0.5 * pw - 0.5 * lw, zt - 0.5 * pw + 0.5 * lw];
    let xl = hx - 0.5 * lw;
    // A landing no deeper than a post stands on two.
    let one = usize::from(zf - zt < pw);
    let lh = (1.2 * rise).min(0.4 * top);
    for s in [-1.0f32, 1.0] {
        let x = s * xp;
        if rails {
            capped(b, x, zn, 0.0, rise + rail_h, pw);
        }
        for zl in legs.into_iter().skip(one) {
            if rails {
                capped(b, s * xl, zl, 0.0, h, lw);
            } else {
                box_at(b, [s * xl, 0.5 * yc, zl], [0.5 * lw, 0.5 * yc, 0.5 * lw]);
            }
        }
        if one == 1 {
            continue;
        }
        // A tie along the landing's side.
        let y = 0.3 * top;
        b.beam(
            [s * xl, y, legs[1]],
            [s * xl, y, legs[0]],
            [1.0, 0.0, 0.0],
            0.24 * lw,
            0.36 * lw,
        );
    }
    // At the back a tie, and a beam under the boards on two knees.
    let zl = legs[1];
    let y = 0.3 * top - 0.5 * lw;
    b.beam(
        [-xl, y, zl],
        [xl, y, zl],
        [0.0, 0.0, 1.0],
        0.23 * lw,
        0.35 * lw,
    );
    b.cuboid(
        [-xp, yc - 0.8 * lh, zl - 0.26 * lw],
        [xp, yc - 0.04 * tt, zl + 0.26 * lw],
    );
    for s in [-1.0f32, 1.0] {
        let y1 = yc - 0.4 * lh;
        let y0 = (y1 - 0.8 * xl).max(0.5 * top);
        let (a, c) = ([s * xl, y0, zl], [0.25 * s * xl, y1, zl]);
        b.beam(a, c, [0.0, 0.0, 1.0], 0.2 * lw, 0.28 * lw);
    }
    if !rails {
        b.tone_since(f0, TIMBER);
        return Ok(());
    }
    // The rail's middle: from the newel to the landing, then level.
    let hh = (0.36 * pw).min(0.12 * rail_h);
    let yr = rail_h - (0.35 * pw).min(0.2 * rail_h) - 1.3 * hh;
    let (y0, y1) = (rise + yr, top + yr);
    let bw = (0.21 * pw).max(0.008 * h);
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
            0..=24 => 1,
            25..=40 => 2,
            41..=52 => 4,
            _ => 6,
        } * if far { 3 } else { 1 };
        for i in (1..n - 1).step_by(every) {
            let z = hz - (i as f32 + 0.45) * run;
            let u = (z - zn) / (zf - zn);
            stick(z, (i + 1) as f32 * rise - 0.5 * tt, y0 + (y1 - y0) * u);
        }
        // On the landing as close as on the stairs.
        let m = if one == 1 {
            0
        } else if far {
            2
        } else {
            (((zf - zt) / run).round() as usize).clamp(2, 5)
        };
        for i in 1..m {
            let z = zf + (zt - zf) * i as f32 / m as f32;
            stick(z, top - 0.5 * tt, y1);
        }
    }
    // Lighter than the posts, so it reads from afar.
    b.part(&["handrails"], WOOD);
    let f0 = b.face_mark();
    for x in [-xp, xp] {
        b.beam([x, y0, zn], [x, y1, zf], [0.0, 1.0, 0.0], hh, 0.46 * pw);
        b.beam(
            [x, y1, zf],
            [x, y1, zt],
            [0.0, 1.0, 0.0],
            0.98 * hh,
            0.45 * pw,
        );
    }
    b.tone_since(f0, 0.9);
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
            // (Not a second ring a rounding step above one that is there.)
            if q[1][1] >= level - 1e-5 * h {
                let t = ((level - q[0][1]) / (q[1][1] - q[0][1])).min(1.0);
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

/// An axe head from the eye to the edge: share of the way, thickness, and
/// the tone up to the next.
const HEAD: &[[f32; 3]] = &[
    [0.0, 0.8, 0.42],
    // A groove sets the poll off, another the eye.
    [0.03, 1.0, 0.14],
    [0.038, 0.86, 0.14],
    [0.052, 0.86, 0.14],
    [0.06, 1.0, 0.42],
    [0.2, 1.0, 0.14],
    [0.21, 0.86, 0.14],
    [0.232, 0.86, 0.14],
    // The hollow cheek, dark from the forge.
    [0.244, 0.98, 0.29],
    [0.3, 0.68, 0.29],
    [0.36, 0.58, 0.29],
    [0.42, 0.52, 0.29],
    [0.51, 0.48, 0.29],
    // A line cut along the bevel.
    [0.6, 0.45, 0.13],
    [0.655, 0.435, 0.13],
    [0.667, 0.36, 0.13],
    [0.69, 0.36, 0.13],
    [0.702, 0.425, 0.5],
    [0.76, 0.42, 0.85],
    [0.95, 0.14, 1.0],
    [1.0, 0.05, 1.0],
];

/// The same from afar.
const HEAD_FAR: &[[f32; 3]] = &[
    [0.0, 0.85, 0.42],
    [0.04, 1.0, 0.4],
    [0.2, 1.0, 0.14],
    [0.244, 0.98, 0.29],
    [0.36, 0.58, 0.29],
    [0.6, 0.45, 0.13],
    [0.702, 0.425, 0.8],
    [0.95, 0.14, 1.0],
    [1.0, 0.05, 1.0],
];

/// Half an axe head along x, from the middle of the eye at `x0` to the
/// cutting edge at `x1`: a thick eye, hollow cheeks with a brass
/// inlay and a broad ground bevel to a curved edge. `y(u)` gives the bottom
/// and top at share `u`.
fn head(b: &mut Builder, x0: f32, x1: f32, t: f32, y: impl Fn(f32) -> (f32, f32)) {
    // Even: the middle of the edge reaches `x1`.
    let far = b.far;
    let (rows, form) = if far { (6usize, HEAD_FAR) } else { (14, HEAD) };
    let secs: Vec<Vec<P3>> = form
        .iter()
        .map(|&[u, thick, _]| {
            let (lo, hi) = y(u);
            let at = |i: usize, s: f32| {
                // The first and last rows are the chamfer along the outline.
                let v = match i {
                    0 => 0.0,
                    i if i == rows => 1.0,
                    i => 0.05 + 0.9 * (i - 1) as f32 / (rows - 2) as f32,
                };
                let q = 2.0 * v - 1.0;
                // Two nicks in the edge.
                let nick = if u == 1.0 && !far && (i == 4 || i == 9) {
                    0.03
                } else {
                    0.0
                };
                let x = x0 + (x1 - x0) * (u - 0.17 * q * q * u * u - nick);
                let k = if i == 0 || i == rows { 0.55 } else { 1.0 };
                [x, lo + (hi - lo) * v, s * k * thick * t]
            };
            let front = (0..=rows).map(|i| at(i, 1.0));
            front.chain((0..=rows).rev().map(|i| at(i, -1.0))).collect()
        })
        .collect();
    let n = 2 * (rows + 1);
    let steel = if b.textured { BLADE } else { METAL };
    b.part(&["head"], steel);
    let (f0, m) = (b.face_mark(), b.mark());
    b.loft(&secs);
    b.box_uvs(f0..b.face_mark());
    // Scoured in some places and dark in others.
    b.shade_since(m, |q| {
        let n = |k: f32| noise3(5, q.map(|x| f64::from(x * k / (x1 - x0).abs()))) as f32;
        0.82 + 0.45 * n(4.3) + 0.2 * n(9.1)
    });
    let bands = form.len() - 1;
    let edge = |f: usize| f < n * bands && f / n >= bands - 2;
    b.tone_by(f0, |f| match (f / n, f % n) {
        (j, _) if j >= bands => 0.4,
        // The outline is worn bright.
        (j, i) if j < bands - 2 && [0, rows - 1, rows + 1, n - 2].contains(&i) => 0.55,
        (j, _) => form[j][2],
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
    // The inlay goes through the cheeks: a leaf with a dark heart between
    // two studs.
    let thick = |x: f32| {
        let u = (x - x0) / (x1 - x0);
        let k = form.windows(2).find(|q| u <= q[1][0]).unwrap_or(&form[..2]);
        t * (k[0][1] + (k[1][1] - k[0][1]) * (u - k[0][0]) / (k[1][0] - k[0][0]))
    };
    let sides = if far { 6 } else { 20 };
    let mut inlay = |v: f32, [hw, hh]: [f32; 2], out: f32, mat: AssetMaterial, tone: f32| {
        let cx = x0 + 0.44 * (x1 - x0);
        let (lo, hi) = y(0.44);
        let cy = lo + v * (hi - lo);
        let ring = |k: f32, out: f32, s: f32| -> Vec<P3> {
            (0..sides)
                .map(|i| {
                    let (si, co) = sincos(TAU * i as f32 / sides as f32);
                    // Long shapes come to a point above and below.
                    let si = if hh > 1.5 * hw {
                        si * si.abs().sqrt()
                    } else {
                        si
                    };
                    let x = cx + k * hw * si;
                    [x, cy + k * hh * co, s * (thick(x) + out * t)]
                })
                .collect()
        };
        b.part(&["head"], mat);
        let f0 = b.face_mark();
        if far {
            b.loft(&[ring(0.95, out, -1.0), ring(0.95, out, 1.0)]);
        } else {
            b.loft(&[
                ring(0.8, out, -1.0),
                ring(1.0, out - 0.05, -1.0),
                ring(1.0, out - 0.05, 1.0),
                ring(0.8, out, 1.0),
            ]);
        }
        b.tone_since(f0, tone);
    };
    let (lo, hi) = y(0.44);
    let (hw, hh) = (0.075 * (x1 - x0).abs(), 0.24 * (hi - lo));
    let stud = 0.35 * hw.min(hh);
    inlay(0.5, [hw, hh], 0.1, BRASS, 1.0);
    inlay(0.5, [0.55 * hw, 0.66 * hh], 0.14, steel, 0.2);
    inlay(0.17, [stud, stud], 0.12, BRASS, 1.0);
    inlay(0.83, [stud, stud], 0.12, BRASS, 1.0);
}

/// Axe standing on its handle, head at the top: a single head (butt at
/// -X, edge at +X, the handle near the butt) or a `double` one (an edge on
/// each side, the handle in the middle). Tags: `handle`, `head` (its straps
/// and inlays too).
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
    // It ends in the eye, a little proud of it, spread by its wedge.
    axe_handle(b, [xh, t, hzh, h - 0.1 * he, he], double, wedge);
    b.tone_since(f0, 0.85);
    // Steel straps down both sides of the handle, riveted through.
    b.part(&["head"], wedge);
    let f0 = b.face_mark();
    for s in [-1.0f32, 1.0] {
        // (Sunk in, so its sides meet the round handle, and pointed below.)
        let at = |y: f32, w: f32, out: f32| {
            let z = [s * 0.2 * hzh, s * out * hzh];
            vec![
                [xh - w * t, h - y * he, z[0]],
                [xh + w * t, h - y * he, z[0]],
                [xh + 0.8 * w * t, h - y * he, z[1]],
                [xh - 0.8 * w * t, h - y * he, z[1]],
            ]
        };
        let mut secs = vec![
            at(1.86, 0.05, 0.78),
            at(1.72, 0.22, 0.88),
            at(1.0, 0.26, 0.94),
        ];
        if s > 0.0 {
            secs.reverse();
        }
        b.loft(&secs);
    }
    b.tone_since(f0, 0.4);
    let pin = |b: &mut Builder, x: f32, y: f32, r: f32, hz: f32| {
        b.part(&["head"], BRASS);
        let m = b.mark();
        let pin = [
            [0.6 * r, -hz],
            [r, -0.95 * hz],
            [r, 0.95 * hz],
            [0.6 * r, hz],
        ];
        if b.far {
            b.lathe(&[[r, -hz], [r, hz]], 5, false, 0.0, 0.0, 1.0, 1.0);
        } else {
            b.lathe(&pin, 12, false, 0.0, 0.0, 1.0, 1.0);
        }
        b.map_from(m, |q| [x + q[0], y - q[2], q[1]]);
    };
    pin(b, xh, h - 1.6 * he, 0.1 * t, hzh);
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
    pin(b, xh, h - 0.55 * he, 0.2 * t, hz);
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
    // Far there are no pivots: the ends go into the roof.
    let end = if far { 0.6 } else { 0.25 };
    let ring = arc([0.0, 1.45, 0.0], [0.25, 0.32], -end, PI + end, m);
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

/// A boulder, or a pile of `pieces` stones around one. Tag: `rocks`.
pub(crate) fn rock(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let size = size_of(AssetKind::Rock, p);
    let n = super::nature::pieces_of(p)?;
    // (The default is a stone with clear layers.)
    let mut rng = Rng::new(seed_of(p) ^ 3, 0x726f_636b);
    let (vm, fm) = (b.mark(), b.face_mark());
    b.part(&["rocks"], ROCK);
    // Per face: its stone, layer and joint.
    let mut joints = boulder(b, &mut rng, [0.0; 2], 1.0);
    let turn = rng.range(0.0, TAU);
    for i in 1..n {
        let a = turn + TAU * (i - 1) as f32 / (n - 1) as f32 + rng.range(-0.4, 0.4);
        let r = rng.range(0.26, 0.5);
        let d = 0.92 + 0.6 * r;
        let (s, co) = sincos(a);
        let more = boulder(b, &mut rng, [d * s, d * co], r);
        joints.extend(more.iter().map(|j| 1024 * i as usize + j));
    }
    b.fill_box_since(vm, fm, size);
    b.group_normals(fm, |f| Some(joints[f]));
    // The layers of a stone share its joints, and so their projection.
    let planes: Vec<usize> = joints.iter().map(|j| j / 1024 * 64 + j % 64).collect();
    b.plane_uvs(fm, &planes);
    // A crag shows the same cracks as a boulder, larger.
    let k = 1.0 / (size.into_iter().fold(0.0, f32::max) / 1.2).max(1.0);
    b.scale_uvs(fm..b.face_mark(), [k; 2]);
    // Lighter on top, darker towards the ground.
    b.shade_since(vm, |q| 0.62 + 0.38 * (q[1] / size[1]).sqrt());
    Ok(())
}
