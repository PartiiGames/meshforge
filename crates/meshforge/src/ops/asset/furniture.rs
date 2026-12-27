//! Chair and table.

use super::build::{dir, sincos};
use super::containers::WOOD_DARK;
use super::{
    err, size_of, AssetKind, AssetMaterial, AssetParams, AssetShape, Builder, DEF_SEGMENTS,
};
use crate::ops::ShapeError;

pub(crate) const WOOD: AssetMaterial = AssetMaterial {
    name: "wood",
    color: [0.40, 0.22, 0.10, 1.0],
    metallic: 0.0,
    roughness: 0.75,
    emissive: None,
};

/// Chair: seat, legs (the rear ones run up as back posts), backrest panel,
/// optional arms. Tags: `seat`, `legs`, `backrest`, `arms` (none of them a
/// built-in tag name, so mirror and edits leave them alone).
pub(crate) fn chair(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let [w, h, d] = size_of(AssetKind::Chair, p);
    let back = p.back.unwrap_or(true);
    let arms = p.arms.unwrap_or(false);
    if arms && !back {
        return Err(err(
            "arms",
            "needs the backrest",
            "arms true only with back true (the default)",
            "drop \"back\":false, or drop \"arms\"",
        ));
    }
    let sh = match (back, p.seat_height) {
        (true, s) => s.unwrap_or(0.5 * h),
        (false, None) => h,
        (false, Some(_)) => {
            return Err(err(
                "seat_height",
                "without a backrest the seat is the top",
                "size's y is the seat height when back is false",
                "drop \"seat_height\" and set \"size\":[w, seat height, d]",
            ))
        }
    };
    if back && !(sh.is_finite() && sh >= 0.15 * h && sh <= 0.85 * h) {
        return Err(err(
            "seat_height",
            format!("must be 0.15..=0.85 of the height ({h} m), got {sh}"),
            format!("{:.3}..={:.3} m", 0.15 * h, 0.85 * h),
            "about half the height for a dining chair, e.g. 0.45 with height 0.9",
        ));
    }
    let lt = (0.09 * w.min(d)).min(0.4 * sh).max(1e-3);
    let st = (0.1 * sh).min(0.06 * w.max(d)).max(1e-3);
    let (hx, hz) = (0.5 * w, 0.5 * d);
    // The back leans: its posts are straight up to the seat and end `rake`
    // further back at the top, where the size ends.
    let rake = if back {
        (0.13 * d).min(0.2 * (h - sh))
    } else {
        0.0
    };
    let zb = -hz + rake;
    // The seat: boards from front to back, a rail under them all round.
    b.part(&["seat"], WOOD);
    let boards = 4;
    for i in 0..boards {
        let x = |k: f32| -hx + w * k / boards as f32;
        // The two middle boards sit a hair lower: a slightly dished seat.
        let low = if i == 1 || i == 2 { 0.06 * st } else { 0.0 };
        b.cuboid(
            [
                x(i as f32 + if i == 0 { 0.0 } else { 0.012 }),
                sh - 0.55 * st - low,
                zb,
            ],
            [
                x(i as f32 + if i == 3 { 1.0 } else { 0.988 }),
                sh - low,
                hz - low,
            ],
        );
    }
    let lx = hx - 0.75 * lt;
    let (zf, zr) = (hz - 0.8 * lt, zb + 0.75 * lt);
    let rt = 0.28 * lt;
    let (y0, y1) = (sh - 1.7 * st, sh - 0.45 * st);
    for z in [zf, zr] {
        b.cuboid([-lx, y0, z - rt], [lx, y1, z + rt]);
    }
    // The far version of a chair with arms goes without the side ones.
    for x in [-lx, lx] {
        if b.far && arms {
            break;
        }
        b.cuboid(
            [x - 0.9 * rt, y0 + 0.05 * st, zr],
            [x + 0.9 * rt, y1 - 0.05 * st, zf],
        );
    }
    // Legs taper to the floor; the rear ones run up as back posts.
    b.part(&["legs"], WOOD);
    let (foot, head) = (0.34 * lt, 0.5 * lt);
    let ztop = -hz + 0.8 * head;
    // The back post's centre at height `y`.
    let zpost = |y: f32| zr + (ztop - zr) * ((y - sh) / (h - sh).max(1e-6)).max(0.0);
    for x in [-lx, lx] {
        b.post(&[
            ([x, 0.0, zf], [foot, foot]),
            ([x, sh - 0.6 * st, zf], [head, head]),
        ]);
        if back {
            b.post(&[
                ([x, 0.0, zr], [foot, foot]),
                ([x, sh, zr], [head, head]),
                ([x, h, ztop], [0.8 * head, 0.8 * head]),
            ]);
        } else {
            b.post(&[
                ([x, 0.0, zr], [foot, foot]),
                ([x, sh - 0.6 * st, zr], [head, head]),
            ]);
        }
    }
    // Stretchers: one on each side, one across between them.
    let rr = 0.2 * lt;
    for x in [-lx, lx] {
        b.cuboid([x - rr, 0.3 * sh, zr], [x + rr, 0.3 * sh + 2.6 * rr, zf]);
    }
    let zm = 0.5 * (zf + zr);
    b.cuboid(
        [-lx, 0.3 * sh + 0.3 * rr, zm - rr],
        [lx, 0.3 * sh + 2.3 * rr, zm + rr],
    );
    if back {
        let above = h - sh;
        // Two rails between the leaning posts and upright slats between
        // the rails.
        b.part(&["backrest"], WOOD);
        let up = dir([0.0, sh, zr], [0.0, h, ztop]);
        let across = [0.0, -up[2], up[1]];
        let rail = |b: &mut Builder, y: f32, hh: f32| {
            b.obox(
                [0.0, y, zpost(y)],
                [[1.0, 0.0, 0.0], up, across],
                [lx, hh, 0.45 * head],
            );
        };
        let (yt, yb) = (h - 0.17 * above, sh + 0.26 * above);
        rail(b, yt, 0.115 * above);
        rail(b, yb, 0.05 * above);
        let slats = 4;
        let room = 2.0 * (lx - 0.8 * head);
        for i in 0..slats {
            let x = -0.5 * room + room * (i as f32 + 0.5) / slats as f32;
            let half = [0.26 * room / slats as f32, 0.24 * head];
            b.post(&[([x, yb, zpost(yb)], half), ([x, yt, zpost(yt)], half)]);
        }
        if arms {
            let ay = sh + (0.4 * above).min(0.25);
            let at = 0.8 * lt;
            b.part(&["arms"], WOOD);
            for x in [-lx, lx] {
                // Rest from the back post to the front, and its support.
                b.cuboid(
                    [x - 0.6 * lt, ay - 0.6 * at, zpost(ay)],
                    [x + 0.6 * lt, ay, hz - 0.02 * lt],
                );
                b.post(&[
                    ([x, sh - 0.5 * st, zf], [0.35 * lt, 0.35 * lt]),
                    ([x, ay - 0.3 * at, zf], [0.28 * lt, 0.28 * lt]),
                ]);
            }
        }
    }
    Ok(())
}

/// Table: top, four legs, apron rails (rectangular tops). Tags: `tabletop`,
/// `legs`, `apron`.
pub(crate) fn table(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let [w, h, d] = size_of(AssetKind::Table, p);
    let shape = p.shape.unwrap_or(AssetShape::Rect);
    if !matches!(shape, AssetShape::Rect | AssetShape::Round) {
        return Err(err(
            "shape",
            "heater is a shield outline, cone a tree's",
            "table shape: rect or round",
            "use \"shape\":\"rect\" or \"round\"",
        ));
    }
    if shape == AssetShape::Round && p.apron == Some(true) {
        return Err(err(
            "apron",
            "applies to rect tables only",
            "apron with shape rect",
            "drop \"apron\" for a round table",
        ));
    }
    let apron = shape == AssetShape::Rect && p.apron.unwrap_or(true);
    let tt = (0.06 * h).min(0.05 * w.min(d)).max(1e-3);
    let lt = (0.09 * w.min(d)).min(0.1 * h).max(1e-3);
    let (hx, hz) = (0.5 * w, 0.5 * d);
    b.part(&["tabletop"], WOOD);
    let (lx, lz) = match shape {
        AssetShape::Rect | AssetShape::Heater | AssetShape::Cone | AssetShape::Palm => {
            // Boards along the length, held by a cross board at each end.
            let n = 5;
            let end = (0.075 * w).min(0.14 * d);
            for s in [-1.0f32, 1.0] {
                let f0 = b.face_mark();
                let (a, c) = (s * hx, s * (hx - end));
                b.cuboid([a.min(c), h - tt, -hz], [a.max(c), h, hz]);
                b.tone_since(f0, 0.8);
            }
            for i in 0..n {
                let z = |k: f32| -hz + d * k / n as f32;
                let f0 = b.face_mark();
                let first = if i == 0 { 0.02 } else { 0.03 };
                let last = if i + 1 == n { 0.98 } else { 0.97 };
                b.cuboid(
                    [-hx + 0.6 * end, h - 0.94 * tt, z(i as f32 + first)],
                    [hx - 0.6 * end, h - 0.04 * tt, z(i as f32 + last)],
                );
                b.tone_since(f0, [1.0, 0.8, 0.93, 0.76, 0.88][i]);
            }
            let (lx, lz) = (hx - 1.5 * lt, hz - 1.5 * lt);
            if !apron {
                // Two cleats from leg to leg hold the boards together.
                for x in [-lx, lx] {
                    b.cuboid(
                        [x - 0.4 * lt, h - 1.9 * tt, -lz],
                        [x + 0.4 * lt, h - 0.9 * tt, lz],
                    );
                }
            }
            (lx, lz)
        }
        AssetShape::Round => {
            let seg = p.segments.unwrap_or(DEF_SEGMENTS);
            b.plank_disc(hx, hz, h - tt, h, 5, seg);
            // Legs on the diagonals, well inside the rim.
            (0.45 * hx, 0.45 * hz)
        }
    };
    b.part(&["legs"], WOOD_DARK);
    for (x, z) in [(-lx, lz), (lx, lz), (-lx, -lz), (lx, -lz)] {
        b.post(&[
            ([x, 0.0, z], [0.32 * lt, 0.32 * lt]),
            ([x, 0.8 * h, z], [0.5 * lt, 0.5 * lt]),
            ([x, h - 0.5 * tt, z], [0.5 * lt, 0.5 * lt]),
        ]);
    }
    if apron {
        let ah = (0.12 * h).min(0.5 * (lx.min(lz) + 0.5 * lt)).max(1e-3);
        let at = 0.4 * lt;
        // Rails run into the legs and the top (no shared vertices).
        let (y0, y1) = (h - tt - ah, h - 0.5 * tt);
        b.part(&["apron"], WOOD_DARK);
        for z in [-lz, lz] {
            b.cuboid([-lx, y0, z - 0.5 * at], [lx, y1, z + 0.5 * at]);
        }
        for x in [-lx, lx] {
            b.cuboid([x - 0.5 * at, y0, -lz], [x + 0.5 * at, y1, lz]);
        }
        // Stretchers: one between each end's legs, one along the middle.
        b.part(&["legs"], WOOD_DARK);
        let (s0, s1) = (0.17 * h, 0.17 * h + 0.6 * lt);
        for x in [-lx, lx] {
            b.cuboid([x - 0.2 * lt, s0, -lz], [x + 0.2 * lt, s1, lz]);
        }
        b.cuboid(
            [-lx, s0 + 0.08 * lt, -0.2 * lt],
            [lx, s1 - 0.08 * lt, 0.2 * lt],
        );
    }
    Ok(())
}

/// Stool: a round (or rect) seat, `legs` straight legs on an ellipse
/// inside it, and rungs between neighbouring legs (rungs sharing a leg at
/// different heights, so no two meet). Tags: `seat`, `legs`, `rungs`.
pub(crate) fn stool(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let [w, h, d] = size_of(AssetKind::Stool, p);
    let shape = p.shape.unwrap_or(AssetShape::Round);
    if !matches!(shape, AssetShape::Rect | AssetShape::Round) {
        return Err(err(
            "shape",
            "heater is a shield outline, cone a tree's",
            "stool shape: round or rect",
            "use \"shape\":\"round\" or \"rect\"",
        ));
    }
    let n = p.legs.unwrap_or(3);
    if !(3..=6).contains(&n) {
        return Err(err(
            "legs",
            format!("must be 3..=6, got {n}"),
            "int, 3 <= legs <= 6",
            "3 for a milking stool, 4 for a bar stool",
        ));
    }
    let rungs = p.rungs.unwrap_or(true);
    let seg = p.segments.unwrap_or(DEF_SEGMENTS);
    let (hx, hz) = (0.5 * w, 0.5 * d);
    let st = (0.08 * h).min(0.1 * w.min(d)).max(1e-3);
    let lt = (0.1 * w.min(d)).min(0.15 * h).max(1e-3);
    b.part(&["seat"], WOOD);
    match shape {
        AssetShape::Round => {
            b.plank_disc(hx, hz, h - st, h, 3, seg);
        }
        _ => {
            for i in 0..3 {
                let x = |k: f32| -hx + w * k / 3.0;
                let i = i as f32;
                b.cuboid(
                    [x(i + if i > 0.0 { 0.01 } else { 0.0 }), h - st, -hz],
                    [x(i + if i < 2.0 { 0.99 } else { 1.0 }), h, hz],
                );
            }
            // Two cleats under the boards hold them together.
            for s in [-1.0f32, 1.0] {
                let z = s * 0.55 * hz;
                b.cuboid(
                    [-0.8 * hx, h - 1.9 * st, z - 0.45 * st],
                    [0.8 * hx, h - 0.9 * st, z + 0.45 * st],
                );
            }
        }
    }
    // Leg centres on an ellipse well inside the seat (a rect seat's four
    // legs sit near its corners).
    let k = if shape == AssetShape::Rect && n == 4 {
        0.95
    } else {
        0.68
    };
    let turn = if n == 4 && shape == AssetShape::Rect {
        std::f32::consts::FRAC_PI_4
    } else {
        0.0
    };
    let centres: Vec<[f32; 2]> = (0..n)
        .map(|i| {
            let (sn, cs) = sincos(turn + std::f32::consts::TAU * i as f32 / n as f32);
            let (sx, sz) = if k > 0.9 {
                // Corners: the unit square's, inset by the leg.
                ((hx - 0.9 * lt) * sn.signum(), (hz - 0.9 * lt) * cs.signum())
            } else {
                (k * hx * sn, k * hz * cs)
            };
            [sx, sz]
        })
        .collect();
    b.part(&["legs"], WOOD);
    let foot = |c: &[f32; 2]| {
        [
            (1.12 * c[0]).clamp(-hx + 0.35 * lt, hx - 0.35 * lt),
            (1.12 * c[1]).clamp(-hz + 0.35 * lt, hz - 0.35 * lt),
        ]
    };
    for c in &centres {
        // Splayed out a little: the foot leans away from the seat's centre.
        let [fx, fz] = foot(c);
        b.post(&[
            ([fx, 0.0, fz], [0.34 * lt, 0.34 * lt]),
            ([c[0], h - 0.5 * st, c[1]], [0.5 * lt, 0.5 * lt]),
        ]);
    }
    if rungs {
        b.part(&["rungs"], WOOD);
        let rt = 0.3 * lt;
        for i in 0..n as usize {
            // Rungs sharing a leg sit at different heights (an odd count
            // gives the last one a third height).
            let level = if n % 2 == 1 && i + 1 == n as usize {
                2.0
            } else {
                (i % 2) as f32
            };
            let y = 0.3 * h + level * 2.5 * rt;
            // The legs' centres at that height.
            let at = |c: &[f32; 2]| {
                let (f, t) = (foot(c), y / (h - 0.5 * st));
                [f[0] + (c[0] - f[0]) * t, f[1] + (c[1] - f[1]) * t]
            };
            let (a, c) = (at(&centres[i]), at(&centres[(i + 1) % n as usize]));
            // Ends a quarter leg inside each leg's centre, so two rungs
            // meeting at a leg never share a corner.
            let (dx, dz) = (c[0] - a[0], c[1] - a[1]);
            let l = (dx * dx + dz * dz).sqrt();
            let (ix, iz) = (0.25 * lt * dx / l, 0.25 * lt * dz / l);
            b.beam(
                [a[0] + ix, y, a[1] + iz],
                [c[0] - ix, y, c[1] - iz],
                [0.0, 1.0, 0.0],
                rt,
                rt,
            );
        }
    }
    Ok(())
}
