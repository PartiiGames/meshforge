//! Barrel and crate.

use super::build::{board_tone, dir, sincos, BOARDS_TONE};
use super::furniture::WOOD;
use super::{err, size_of, AssetKind, AssetMaterial, AssetParams, Builder, DEF_SEGMENTS};
use crate::ops::ShapeError;
use std::f32::consts::TAU;

pub(crate) const METAL: AssetMaterial = AssetMaterial {
    name: "metal",
    color: [0.32, 0.32, 0.34, 1.0],
    metallic: 0.8,
    roughness: 0.4,
    emissive: None,
};

pub(crate) const WOOD_DARK: AssetMaterial = AssetMaterial {
    name: "wood_dark",
    color: [0.22, 0.12, 0.05, 1.0],
    metallic: 0.0,
    roughness: 0.8,
    emissive: None,
};

/// Hoop heights as fractions of the barrel's height.
fn hoop_heights(n: u32) -> Vec<f32> {
    match n {
        0 => vec![],
        1 => vec![0.5],
        2 => vec![0.15, 0.85],
        3 => vec![0.12, 0.5, 0.88],
        4 => vec![0.1, 0.27, 0.73, 0.9],
        _ => (0..n)
            .map(|i| 0.08 + 0.84 * i as f32 / (n - 1) as f32)
            .collect(),
    }
}

/// Barrel: staves side by side, planked heads sunk between their ends (the
/// top one tagged `lid` too) and metal hoops that follow the curve.
/// Tags: `body`, `lid`, `hoops`.
pub(crate) fn barrel(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let [w, h, d] = size_of(AssetKind::Barrel, p);
    let hoops = p.hoops.unwrap_or(4);
    if hoops > 8 {
        return Err(err(
            "hoops",
            format!("must be 0..=8, got {hoops}"),
            "int, 0 <= hoops <= 8",
            "4 is typical",
        ));
    }
    let bulge = p.bulge.unwrap_or(0.15);
    if !(bulge.is_finite() && (0.0..=0.5).contains(&bulge)) {
        return Err(err(
            "bulge",
            format!("must be 0..=0.5, got {bulge}"),
            "number, 0 <= bulge <= 0.5 (middle radius / end radius - 1)",
            "0.15 is a classic barrel, 0 a straight drum",
        ));
    }
    let seg = p.segments.unwrap_or(DEF_SEGMENTS);
    // Unit radius space: the body's middle radius is 1; scaled to the size
    // at the end.
    let r_end = 1.0 / (1.0 + bulge);
    let radius = |t: f32| {
        let u = 2.0 * t - 1.0;
        r_end + (1.0 - r_end) * (1.0 - u * u)
    };
    let (vm, fm) = (b.mark(), b.face_mark());
    let (sx, sz) = (0.5 * w, 0.5 * d);
    // Rings finer than this cost triangles nobody sees.
    let ring = seg.min(48);
    // Staves: curved boards side by side, no two quite the same width or
    // radius, their long edges chamfered so the seams read as grooves.
    let n = (seg / 2).clamp(6, 24);
    let step = TAU / n as f32;
    let wob = |k: u32, a: f32| {
        let x = a * (k % n) as f32 + 0.37;
        x - x.floor() - 0.5
    };
    let (thick, groove) = (0.1, 0.022);
    if b.far {
        // One solid: the staves are the sides, both ends sunk.
        let n = n.min(16);
        let rows = if bulge > 0.0 { 4 } else { 1 };
        let (inner, rl) = (0.985 * r_end - thick, radius(0.045) - 0.6 * thick);
        let mut prof = vec![[rl, 0.045 * h], [inner, 0.0], [0.985 * r_end, 0.0]];
        prof.extend((1..rows).map(|i| {
            let t = i as f32 / rows as f32;
            [radius(t), t * h]
        }));
        prof.extend([[0.985 * r_end, h], [inner, h], [rl, 0.955 * h]]);
        b.part(&["body"], WOOD);
        let f0 = b.face_mark();
        b.lathe(&prof, n, false, 0.0, 0.0, sx, sz);
        let sides = (prof.len() - 1) * n as usize;
        b.turn_uvs(f0..f0 + sides);
        b.tone_by(f0, &|f| {
            if f < sides {
                board_tone((f % n as usize) as f32)
            } else {
                0.64 * BOARDS_TONE
            }
        });
        b.dress(f0 + sides + 1, &["body", "lid"], WOOD);
        let fr = hoop_heights(hoops);
        if !fr.is_empty() {
            b.part(&["hoops"], METAL);
        }
        for f in fr {
            let (y0, y1) = (
                ((f - 0.0275) * h).max(0.01 * h),
                ((f + 0.0275) * h).min(0.99 * h),
            );
            let (ra, rb) = (radius(y0 / h), radius(y1 / h));
            let mut band = vec![
                [ra + 0.028, y0],
                [rb + 0.028, y1],
                [0.5 * (ra + rb) - 0.04, 0.5 * (y0 + y1)],
            ];
            if seg >= 32 && hoops <= 4 {
                // A chamfer that catches the light.
                band[1][1] -= 0.18 * (y1 - y0);
                band.insert(2, [rb + 0.012, y1]);
            }
            b.lathe(&band, n, true, 0.0, 0.0, sx, sz);
        }
        b.fill_box_since(vm, fm, [w, h, d]);
        return Ok(());
    }
    b.part(&["body"], WOOD);
    for k in 0..n {
        let edge = |k: u32| step * (k as f32 + 0.22 * wob(k, 0.618_034));
        let a0 = edge(k) + 0.004;
        let a1 = if k + 1 == n {
            TAU + edge(0)
        } else {
            edge(k + 1)
        } - 0.004;
        let c = 0.09 * (a1 - a0);
        let jit = 1.0 + 0.012 * wob(k, 0.754_878);
        // Fewer bends at a coarse setting.
        let rows = (seg / 6).clamp(3, 5);
        let secs: Vec<Vec<[f32; 3]>> = (0..=rows)
            .map(|i| {
                let t = i as f32 / rows as f32;
                let end = if i == 0 || i == rows { 0.985 } else { 1.0 };
                let r = radius(t) * jit * end;
                [
                    (a0, r - groove),
                    (a0 + c, r),
                    (0.5 * (a0 + a1), r),
                    (a1 - c, r),
                    (a1, r - groove),
                    (a1, r - thick),
                    (a0, r - thick),
                ]
                .iter()
                .map(|&(a, r)| {
                    let (s, co) = sincos(a);
                    [r * s * sx, t * h, r * co * sz]
                })
                .collect()
            })
            .collect();
        b.loft(&secs);
    }
    // Heads: planked discs sunk below the staves' ends, in their groove.
    let sunk = 0.045;
    let rl = radius(sunk) - 0.6 * thick;
    b.part(&["body", "lid"], WOOD);
    let (y0, y1) = ((1.0 - 1.9 * sunk) * h, (1.0 - sunk) * h);
    let (m, f0) = (b.mark(), b.face_mark());
    b.plank_disc(rl * sx, rl * sz, y0, y1, 5, ring);
    b.tone_since(f0, 0.92);
    b.shade_since(m, &|q| {
        // Dark where the lid meets the staves.
        let (x, z) = (q[0] / (rl * sx), q[2] / (rl * sz));
        1.0 - 0.4 * (x * x + z * z) * (x * x + z * z)
    });
    b.part(&["body"], WOOD);
    b.lathe(
        &[[rl, 0.4 * sunk * h], [rl, sunk * h]],
        ring,
        false,
        0.0,
        0.0,
        sx,
        sz,
    );
    let fr = hoop_heights(hoops);
    if !fr.is_empty() {
        b.part(&["hoops"], METAL);
        let (ht, hw) = (0.03, 0.055 * h);
        for (i, &f) in fr.iter().enumerate() {
            let (y0, y1) = (
                (f * h - 0.5 * hw).max(0.01 * h),
                (f * h + 0.5 * hw).min(0.99 * h),
            );
            // The band leans with the barrel's side.
            let (ra, rb) = (radius(y0 / h), radius(y1 / h));
            let e = 0.12 * (y1 - y0);
            b.lathe(
                &[
                    [ra + 0.6 * ht, y0],
                    [ra + ht, y0 + e],
                    [rb + ht, y1 - e],
                    [rb + 0.6 * ht, y1],
                    [0.5 * (ra + rb) - 0.03, 0.5 * (y0 + y1)],
                ],
                ring,
                true,
                0.0,
                0.0,
                sx,
                sz,
            );
            // Two rivets where the band's ends overlap.
            for s in [-1.0f32, 1.0] {
                let at = 0.6 + 2.1 * i as f32 + 0.07 * s;
                let (s, c) = sincos(at);
                // On the hoop's flat sides, not the circle around them.
                let half = 0.5 * TAU / ring as f32;
                let off = at - (at / (2.0 * half)).floor() * 2.0 * half - half;
                let r = (0.5 * (ra + rb) + ht) * sincos(half).1 / sincos(off).1;
                let k = 0.02 * sx.min(sz).min(h);
                let bevel = std::mem::take(&mut b.bevel);
                b.obox(
                    [r * s * sx, f * h, r * c * sz],
                    [[c, 0.0, -s], [0.0, 1.0, 0.0], [s, 0.0, c]],
                    [k, k, k],
                );
                b.bevel = bevel;
            }
        }
    }
    b.fill_box_since(vm, fm, [w, h, d]);
    Ok(())
}

/// Crate: planked sides around a dark core, 12 edge beams standing proud
/// of them, and a diagonal brace on each side. Tags: `body`, `frame`,
/// `braces`.
pub(crate) fn crate_box(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let [w, h, d] = size_of(AssetKind::Crate, p);
    let braces = p.braces.unwrap_or(true);
    let fb = 0.12 * w.min(h).min(d);
    let ft = 0.35 * fb;
    let (hx, hz) = (0.5 * w, 0.5 * d);
    // The core shows only through the gaps between the planks.
    let ci = ft + 0.3 * fb;
    b.part(&["body"], WOOD_DARK);
    let f0 = b.face_mark();
    let far = b.far;
    // Far away its underside stands for the boards below it.
    let bottom = if far { ft } else { ci };
    b.cuboid([-hx + ci, bottom, -hz + ci], [hx - ci, h - ci, hz - ci]);
    b.tone_since(f0, 0.35);
    if far {
        // (The box's faces: -x, +x, -y, ...)
        b.dress(f0 + 2, &["body"], WOOD);
        b.tone_by(f0, &|f| if f == 2 { BOARDS_TONE } else { 0.35 });
    }
    b.part(&["body"], WOOD);
    let boards = 4;
    let gap = 0.02;
    // Four boards per side: `lo..hi` is split, `f(a, c)` places one.
    let mut split = |lo: f32, hi: f32, f: &mut dyn FnMut(&mut Builder, f32, f32)| {
        for i in 0..boards {
            let at = |t: f32| lo + (hi - lo) * t / boards as f32;
            f(b, at(i as f32 + gap), at(i as f32 + 1.0 - gap));
        }
    };
    let (e, ch) = (0.6 * fb, 0.37 * fb);
    for s in [-1.0f32, 1.0] {
        let slab = |half: f32| {
            let (a, c) = (s * (half - ft), s * (half - ft - ch));
            (a.min(c), a.max(c))
        };
        let (z0, z1) = slab(hz);
        split(e, h - e, &mut |b, a, c| {
            b.cuboid([-hx + e, a, z0], [hx - e, c, z1])
        });
        let (x0, x1) = slab(hx);
        split(e, h - e, &mut |b, a, c| {
            b.cuboid([x0, a, -hz + e], [x1, c, hz - e])
        });
        if far && s < 0.0 {
            continue;
        }
        let (y0, y1) = if s < 0.0 {
            (ft, ft + ch)
        } else {
            (h - ft - ch, h - ft)
        };
        split(-hz + e, hz - e, &mut |b, a, c| {
            b.cuboid([-hx + e, y0, a], [hx - e, y1, c])
        });
    }
    b.part(&["frame"], WOOD_DARK);
    // Corner posts, full height.
    for (x, z) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
        let (x0, x1) = if x < 0.0 {
            (-hx, -hx + fb)
        } else {
            (hx - fb, hx)
        };
        let (z0, z1) = if z < 0.0 {
            (-hz, -hz + fb)
        } else {
            (hz - fb, hz)
        };
        b.cuboid([x0, 0.0, z0], [x1, h, z1]);
    }
    // Rails between the posts, bottom and top: they run into the posts
    // and are a little thinner, so no two parts share a vertex or a
    // coplanar face.
    let (i0, i1) = (0.06 * fb, 0.94 * fb);
    for (y0, y1) in [(i0, i1), (h - i1, h - i0)] {
        for (z0, z1) in [(-hz + i0, -hz + i1), (hz - i1, hz - i0)] {
            b.cuboid([-hx + 0.5 * fb, y0, z0], [hx - 0.5 * fb, y1, z1]);
        }
        for (x0, x1) in [(-hx + i0, -hx + i1), (hx - i1, hx - i0)] {
            b.cuboid([x0, y0, -hz + 0.5 * fb], [x1, y1, hz - 0.5 * fb]);
        }
    }
    if braces {
        b.part(&["braces"], WOOD_DARK);
        let bw = 0.4 * fb;
        // Both ends run on into the frame's corners.
        let e = 0.45 * fb;
        let (ya, yb) = (e, h - e);
        // Front and back (in the XY plane), then left and right (ZY); each
        // sinks into the planks and stays inside the frame's outer faces.
        let (off, half) = (0.75 * ft, 0.45 * ft);
        for z in [hz - off, -hz + off] {
            let (a, c) = ([-hx + e, ya, z], [hx - e, yb, z]);
            brace(b, a, c, [0.0, 0.0, 1.0], bw, half);
        }
        for x in [hx - off, -hx + off] {
            let (a, c) = ([x, ya, hz - e], [x, yb, -hz + e]);
            brace(b, a, c, [1.0, 0.0, 0.0], bw, half);
        }
    }
    Ok(())
}

/// Treasure chest: a planked, hollow body and an arched planked lid, both
/// with metal bands, and a lock on the front. The lid is hinged along its
/// back lower edge and turned `open` degrees; the size is the closed
/// chest's. Tags: `body`, `lid` (all of the lid: turn it as one), `bands`,
/// `lock`.
pub(crate) fn treasure_chest(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let [w, h, d] = size_of(AssetKind::TreasureChest, p);
    let open = p.open.unwrap_or(0.0);
    if !(open.is_finite() && (0.0..=110.0).contains(&open)) {
        return Err(err(
            "open",
            format!("must be 0..=110, got {open}"),
            "degrees the lid is turned back, 0 (closed) to 110",
            "0 is closed, 100 rests wide open",
        ));
    }
    let (hx, hz) = (0.5 * w, 0.5 * d);
    let lo = w.min(h).min(d);
    let t = 0.07 * lo; // board thickness
    let mt = 0.03 * lo; // metal thickness, proud of the boards
    let yl = CHEST_HINGE * h; // where the lid starts
    let (bx, bz) = (hx - mt, hz - mt);
    // The order the tags are listed in.
    b.part(&["body", "lid", "bands", "lock"], WOOD);
    b.part(&["body"], WOOD);
    // The far version has a solid lid unless the chest is open; the walls
    // of an open one are single boards.
    let hollow = !b.far || open > 0.0;
    let rows = if b.far && hollow { 1 } else { 3 };
    b.mixed = rows == 1;
    for i in 0..rows {
        let y = |k: f32| mt + (yl - mt) * k / rows as f32;
        let (y0, y1) = (y(i as f32 + 0.012), y(i as f32 + 0.988));
        for s in [-1.0f32, 1.0] {
            let (a, c) = (s * bz, s * (bz - t));
            b.cuboid([-bx, y0, a.min(c)], [bx, y1, a.max(c)]);
            let (a, c) = (s * (bx - 0.02 * t), s * (bx - t));
            b.cuboid(
                [a.min(c), y0 + 0.02 * t, -bz + 0.9 * t],
                [a.max(c), y1 - 0.02 * t, bz - 0.9 * t],
            );
        }
    }
    b.mixed = false;
    let f0 = b.face_mark();
    b.cuboid(
        [-bx + 0.5 * t, 0.5 * mt, -bz + 0.5 * t],
        [bx - 0.5 * t, mt + t, bz - 0.5 * t],
    );
    b.tone_since(f0, 0.55);
    // Bands around the body: bottom and top rims, corner straps and two
    // uprights that meet the lid's.
    b.part(&["bands"], METAL);
    let bw = 0.1 * lo;
    let band_x = 0.52 * hx;
    for (y0, y1) in [(0.0, bw), (yl - bw, yl - 0.004 * h)] {
        for s in [-1.0f32, 1.0] {
            // The hinges lie on the upper band at the back.
            let z = if s < 0.0 && y0 > 0.0 {
                hz - 0.07 * mt
            } else {
                hz
            };
            let (a, c) = (s * z, s * (hz - 1.6 * mt));
            b.cuboid([-hx, y0, a.min(c)], [hx, y1, a.max(c)]);
            let (a, c) = (s * (hx - 0.04 * mt), s * (hx - 1.6 * mt));
            b.cuboid(
                [a.min(c), y0 + 0.04 * mt, -hz + mt],
                [a.max(c), y1 - 0.04 * mt, hz - mt],
            );
        }
    }
    let (u0, u1) = (0.6 * bw, yl - 0.6 * bw);
    let z_in = 1.5 * mt;
    for s in [-1.0f32, 1.0] {
        let zf = s * (hz - 0.15 * mt);
        let zb = s * (hz - z_in);
        for x in [-band_x, band_x] {
            b.cuboid(
                [x - 0.45 * bw, u0, zf.min(zb)],
                [x + 0.45 * bw, u1, zf.max(zb)],
            );
        }
        // Corner straps wrap the corners: one square bar round each.
        for x in [-1.0f32, 1.0] {
            let (a, c) = (x * (hx - 0.1 * mt), x * (hx - bw));
            b.cuboid(
                [a.min(c), u0, zf.min(s * (hz - bw))],
                [a.max(c), u1, zf.max(s * (hz - bw))],
            );
        }
    }
    // The lock: a plate on the body, its hasp on the lid.
    b.part(&["lock"], METAL);
    let lk = 0.13 * lo;
    let plate = |b: &mut Builder, y0: f32, y1: f32, k: f32, z1: f32| {
        b.cuboid([-k * lk, y0, hz - z_in], [k * lk, y1, z1]);
    };
    // Everything stays inside the size: the plate is flush with the bands.
    plate(
        b,
        yl - 2.0 * lk,
        yl - 0.01 * h,
        1.0,
        hz - 0.3 * mt + 0.25 * mt,
    );
    let f0 = b.face_mark();
    b.cuboid(
        [-0.16 * lk, yl - 1.5 * lk, hz - mt],
        [0.16 * lk, yl - 0.9 * lk, hz - 0.01 * mt],
    );
    b.tone_since(f0, 0.12);
    // Hinges: a leaf on the body and one on the lid, meeting at the hinge
    // line, so the lid hangs on them at any angle.
    b.part(&["bands"], METAL);
    for x in [-0.8 * band_x, 0.8 * band_x] {
        if b.far {
            break;
        }
        b.cuboid(
            [x - 0.5 * bw, yl - 2.6 * mt, -hz],
            [x + 0.5 * bw, yl + 0.9 * mt, -hz + 1.5 * mt],
        );
    }
    // A rod along the hinge line closes the gap behind an open lid.
    if hollow {
        b.tube(
            &[[-0.93 * hx, yl, -hz + mt], [0.93 * hx, yl, -hz + mt]],
            &[0.92 * mt, 0.92 * mt],
            if b.far { 4 } else { 8 },
            [0.0, 1.0, 0.0],
        );
    }
    // The lid: boards on a half ellipse from the front edge over to the
    // hinge, end panels, and arched bands over the boards.
    let lid = b.mark();
    let (rz, ry) = (bz, h - yl - mt - 0.004 * h);
    let on = |a: f32, k: f32| {
        let (s, c) = sincos(a);
        [c * (rz + k), yl + 0.004 * h + s * (ry + k)]
    };
    b.part(&["lid"], WOOD);
    let n = if b.far { 6 } else { 7 };
    let half = 0.5 * TAU;
    for i in 0..n {
        if !hollow {
            break;
        }
        let (a0, a1) = (half * i as f32 / n as f32, half * (i + 1) as f32 / n as f32);
        let g = 0.012;
        let c = 0.12 * t;
        if b.far {
            let ring = |x: f32| -> Vec<[f32; 3]> {
                [on(a0, 0.0), on(a1, 0.0), on(a1 - g, -t), on(a0 + g, -t)]
                    .iter()
                    .map(|q| [x, q[1], q[0]])
                    .collect()
            };
            b.loft(&[ring(-bx), ring(bx)]);
            continue;
        }
        let ring = |x: f32| -> Vec<[f32; 3]> {
            [
                on(a0 + g, -c),
                on(a0 + 3.0 * g, 0.0),
                on(0.5 * (a0 + a1), 0.0),
                on(a1 - 3.0 * g, 0.0),
                on(a1 - g, -c),
                on(a1 - g, -t),
                on(0.5 * (a0 + a1), -t),
                on(a0 + g, -t),
            ]
            .iter()
            .map(|q| [x, q[1], q[0]])
            .collect()
        };
        b.loft(&[ring(-bx), ring(bx)]);
    }
    let arc = |k: f32, m: usize| -> Vec<[f32; 2]> {
        (0..=m).map(|i| on(half * i as f32 / m as f32, k)).collect()
    };
    if hollow {
        let m = if b.far { n } else { 14 };
        for s in [-1.0f32, 1.0] {
            let (a, c) = (s * (bx - 0.1 * t), s * (bx - 0.9 * t));
            b.prism_x(&arc(-0.8 * t, m), None, a.min(c), a.max(c));
        }
    } else {
        // One solid lid; its faces after the two ends are the boards.
        let f0 = b.face_mark();
        b.prism_x(&arc(0.0, n), None, -bx, bx);
        b.grain_uvs(f0 + 2, [1.0, 0.0, 0.0], [0.0; 2]);
        b.tone_by(f0, &|f| match f {
            0 | 1 => BOARDS_TONE,
            _ => board_tone(f as f32),
        });
    }
    b.part(&["lid", "bands"], METAL);
    for x in [-0.8 * band_x, 0.8 * band_x] {
        if b.far {
            break;
        }
        b.cuboid(
            [x - 0.45 * bw, yl - 0.7 * mt, -hz + 0.05 * mt],
            [x + 0.45 * bw, yl + 2.6 * mt, -hz + 1.35 * mt],
        );
    }
    let ends = hx - 0.5 * bw;
    for x in [-ends, -band_x, band_x, ends] {
        let m = if b.far { n } else { 14 };
        let e = if x.abs() == ends { 0.5 * bw } else { 0.45 * bw };
        let k = if x.abs() == ends { 1.0 } else { 0.85 } * mt;
        // An arched strap: a section swept over the half ellipse.
        let secs: Vec<Vec<[f32; 3]>> = (0..=m)
            .map(|i| {
                let a = half * i as f32 / m as f32;
                let (o, q) = (on(a, k), on(a, -0.4 * mt));
                if b.far {
                    // Three-sided, its edge in the lid.
                    return vec![[x, q[1], q[0]], [x - e, o[1], o[0]], [x + e, o[1], o[0]]];
                }
                vec![
                    [x - e, q[1], q[0]],
                    [x - e, o[1], o[0]],
                    [x + e, o[1], o[0]],
                    [x + e, q[1], q[0]],
                ]
            })
            .collect();
        b.loft(&secs);
    }
    b.part(&["lid", "lock"], METAL);
    let z1 = hz - 0.02 * mt;
    b.cuboid(
        [-0.55 * lk, yl - 0.7 * lk, hz - 0.9 * mt],
        [0.55 * lk, yl + 0.9 * lk, z1],
    );
    if open > 0.0 {
        let (s, c) = sincos(open.to_radians());
        let (y0, z0) = (yl, -hz);
        b.map_from(lid, &|q| {
            let (y, z) = (q[1] - y0, q[2] - z0);
            [q[0], y0 + y * c + z * s, z0 + z * c - y * s]
        });
    }
    Ok(())
}

/// Height of a chest's hinge line (at the back, z = -depth / 2) as a share
/// of its height.
pub(crate) const CHEST_HINGE: f32 = 0.56;

/// A board from `a` to `c` (shortened by `inset` at both ends), lying in
/// the plane with normal `n`: half width `hw`, half thickness `ht`.
fn brace(b: &mut Builder, a: [f32; 3], c: [f32; 3], n: [f32; 3], hw: f32, ht: f32) {
    let ax = dir(a, c);
    let len = ((c[0] - a[0]).powi(2) + (c[1] - a[1]).powi(2) + (c[2] - a[2]).powi(2)).sqrt();
    let side = [
        n[1] * ax[2] - n[2] * ax[1],
        n[2] * ax[0] - n[0] * ax[2],
        n[0] * ax[1] - n[1] * ax[0],
    ];
    let mid = [
        0.5 * (a[0] + c[0]),
        0.5 * (a[1] + c[1]),
        0.5 * (a[2] + c[2]),
    ];
    let half = (0.5 * len - 0.4 * hw).max(hw);
    b.obox(mid, [ax, side, n], [half, hw, ht]);
}
