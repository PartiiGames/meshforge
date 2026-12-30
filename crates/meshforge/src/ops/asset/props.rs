//! Lantern, rowing boat, market stall and well.

use super::build::sincos;
use super::buildings::{ROOF, STONE};
use super::containers::{METAL, WOOD_DARK};
use super::furniture::WOOD;
use super::nature::{blob, Rng};
use super::{size_of, AssetKind, AssetMaterial, AssetParams, Builder, DEF_SEGMENTS};
use crate::ops::ShapeError;
use std::f32::consts::{PI, TAU};

type P3 = [f32; 3];

const fn plain(name: &'static str, rgb: [f32; 3], roughness: f32) -> AssetMaterial {
    AssetMaterial {
        name,
        color: [rgb[0], rgb[1], rgb[2], 1.0],
        metallic: 0.0,
        roughness,
        emissive: None,
    }
}

pub(super) const LANTERN_GLASS: AssetMaterial = AssetMaterial {
    name: "lantern_glass",
    color: [1.0, 0.86, 0.6, 0.3],
    metallic: 0.0,
    roughness: 0.08,
    emissive: None,
};
pub(super) const FLAME: AssetMaterial = AssetMaterial {
    name: "flame",
    color: [0.6, 0.2, 0.02, 1.0],
    metallic: 0.0,
    roughness: 0.6,
    emissive: Some([1.0, 0.36, 0.05]),
};
const ROPE: AssetMaterial = plain("rope", [0.5, 0.37, 0.2], 0.95);
const WATER: AssetMaterial = plain("water", [0.03, 0.12, 0.16], 0.08);
pub(super) const CANVAS: AssetMaterial = plain("canvas", [0.8, 0.76, 0.66], 0.95);
const CANVAS_RED: AssetMaterial = plain("canvas_red", [0.45, 0.035, 0.03], 0.95);
const FRUIT: AssetMaterial = plain("fruit", [0.75, 0.16, 0.04], 0.45);
const GREENS: AssetMaterial = plain("greens", [0.2, 0.42, 0.07], 0.6);

/// Points on an arc in the plane of `x` and `y`, `m + 1` of them.
pub(super) fn arc(c: P3, r: [f32; 2], a0: f32, a1: f32, m: usize) -> Vec<P3> {
    (0..=m)
        .map(|i| {
            let (s, co) = sincos(a0 + (a1 - a0) * i as f32 / m as f32);
            [c[0] + r[0] * co, c[1] + r[1] * s, c[2]]
        })
        .collect()
}

/// Hand lantern: a square iron foot and roof with four corner bars, glass
/// between them, a candle with a glowing flame inside, and a carrying ring
/// that runs into two lugs on the roof. Tags: `frame`, `panes`, `candle`,
/// `flame`, `handle`.
pub(crate) fn lantern(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let size = size_of(AssetKind::Lantern, p);
    let (vm, fm) = (b.mark(), b.face_mark());
    // Built 1 wide and deep, 1.8 high, then scaled.
    b.bevel = 0.02;
    // Heights at which the bars and the panes begin, in the foot.
    let (bar, pane) = if b.far { (0.08, 0.09) } else { (0.13, 0.14) };
    let sq = |y: f32, k: f32| ([0.0, y, 0.0], [k, k]);
    b.part(&["frame"], METAL);
    if b.far {
        // Their cut corners are part of the outline.
        b.post_cut(&[sq(0.0, 0.5), sq(0.08, 0.5), sq(0.1, 0.43)], false);
        let roof = [sq(1.02, 0.45), sq(1.1, 0.5), sq(1.28, 0.23), sq(1.44, 0.23)];
        b.post_cut(&roof, false);
    } else {
        b.post(&[sq(0.0, 0.5), sq(0.07, 0.5), sq(0.1, 0.44), sq(0.16, 0.42)]);
        b.post(&[
            sq(1.02, 0.42),
            sq(1.05, 0.5),
            sq(1.1, 0.5),
            sq(1.26, 0.22),
            sq(1.3, 0.2),
            sq(1.38, 0.2),
            sq(1.4, 0.26),
            sq(1.44, 0.24),
        ]);
    }
    for (x, z) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
        let (x, z) = (0.36 * x, 0.36 * z);
        b.post(&[
            ([x, bar, z], [0.045, 0.045]),
            ([x, 1.04, z], [0.045, 0.045]),
        ]);
    }
    // One bar across the middle of each side.
    for s in [-1.0f32, 1.0] {
        let z = 0.365 * s;
        b.cuboid([-0.36, 0.56, z - 0.018], [0.36, 0.6, z + 0.018]);
        b.cuboid([z - 0.017, 0.561, -0.36], [z + 0.017, 0.599, 0.36]);
    }
    b.part(&["panes"], LANTERN_GLASS);
    let bevel = std::mem::take(&mut b.bevel);
    b.cuboid([-0.35, pane, -0.35], [0.35, 1.03, 0.35]);
    b.bevel = bevel;
    if b.far {
        b.part(&["candle"], CANVAS);
        let wax = [[0.14, 0.095], [0.14, 0.52]];
        b.lathe(&wax, 5, false, 0.0, 0.0, 1.0, 1.0);
        b.part(&["flame"], FLAME);
        let flame = [[0.05, 0.51], [0.115, 0.64], [0.02, 0.9]];
        b.lathe(&flame, 5, false, 0.0, 0.0, 1.0, 1.0);
        b.part(&["handle"], METAL);
        let ring = arc([0.0, 1.45, 0.0], [0.24, 0.32], -0.25, PI + 0.25, 6);
        b.tube(&ring, &[0.034; 7], 3, [0.0, 0.0, 1.0]);
        b.fill_box_since(vm, fm, size);
        let k = size[1] / 1.8;
        b.scale_uvs(fm..b.face_mark(), [k, k]);
        return Ok(());
    }
    b.part(&["candle"], CANVAS);
    b.lathe(
        &[[0.14, 0.15], [0.14, 0.5], [0.1, 0.53]],
        12,
        false,
        0.0,
        0.0,
        1.0,
        1.0,
    );
    b.part(&["flame"], FLAME);
    b.lathe(
        &[
            [0.03, 0.51],
            [0.1, 0.6],
            [0.09, 0.69],
            [0.045, 0.8],
            [0.008, 0.9],
        ],
        10,
        false,
        0.0,
        0.0,
        1.0,
        1.0,
    );
    b.part(&["handle"], METAL);
    let ring = arc([0.0, 1.45, 0.0], [0.24, 0.32], -0.25, PI + 0.25, 14);
    b.tube(&ring, &[0.028; 15], 8, [0.0, 0.0, 1.0]);
    for s in [-1.0f32, 1.0] {
        b.cuboid([s * 0.2 - 0.05, 1.32, -0.05], [s * 0.2 + 0.05, 1.45, 0.05]);
    }
    b.fill_box_since(vm, fm, size);
    let k = size[1] / 1.8;
    b.scale_uvs(fm..b.face_mark(), [k, k]);
    Ok(())
}

/// Rowing boat, bow at +Z: a clinker hull (overlapping strakes) with solid
/// stem and transom, a rail along each gunwale, three thwarts and a pair of
/// oars laid across them. Tags: `hull`, `gunwales`, `seats`, `oars`.
pub(crate) fn boat(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let size = size_of(AssetKind::Boat, p);
    let (vm, fm) = (b.mark(), b.face_mark());
    // Built 1.3 x 0.6 x 3, then scaled. `t` runs from stern to bow.
    b.bevel = 0.012;
    let zs = |t: f32| -1.5 + 3.0 * t;
    let beam = |t: f32| {
        // Full from the transom to the middle, closing to the stem.
        let u = ((t - 0.4) / 0.6).max(0.0);
        let v = ((0.4 - t) / 0.4).max(0.0);
        0.62 * (1.0 - 0.95 * u * u * (0.35 + 0.65 * u)) * (1.0 - 0.3 * v * v)
    };
    let rail = |t: f32| 0.44 + 0.16 * (t - 0.42) * (t - 0.42) / 0.34;
    let keel = |t: f32| {
        let u = ((t - 0.72) / 0.28).max(0.0);
        0.14 * u * u + 0.05 * (1.0 - t) * (1.0 - t)
    };
    let floor = |t: f32| keel(t) + 0.09;
    // Outer side: share of the beam at a share of the height.
    let side = |v: f32| {
        let q = 1.0 - v;
        (1.0 - q * q * q).max(0.0).sqrt() * (0.88 + 0.12 * v)
    };
    let strakes = 4;
    let section = |t: f32, solid: bool| -> Vec<P3> {
        let (w, g, k, z) = (beam(t), rail(t), keel(t), zs(t));
        let mut right: Vec<[f32; 2]> = Vec::new();
        for j in 0..strakes {
            // Each board's lower edge stands out over the one below.
            let v = |e: f32| 1.0 - (j as f32 + e) / strakes as f32;
            let lap = 0.016;
            right.push([w * side(v(0.0)), k + (g - k) * v(0.0)]);
            right.push([w * side(v(0.9)) + lap, k + (g - k) * v(0.92)]);
        }
        right.push([0.03, k]);
        let inner: Vec<[f32; 2]> = if solid {
            vec![
                [0.93 * w, g - 0.004],
                [0.5 * w, g - 0.006],
                [0.1 * w, g - 0.007],
            ]
        } else {
            let f = floor(t);
            vec![
                [(w - 0.045).max(0.4 * w), g - 0.004],
                [(0.86 * w - 0.045).max(0.3 * w), 0.5 * (f + g)],
                [0.42 * w, f],
            ]
        };
        let mut ring: Vec<P3> = right.iter().map(|q| [q[0], q[1], z]).collect();
        ring.extend(right.iter().rev().map(|q| [-q[0], q[1], z]));
        ring.extend(inner.iter().map(|q| [-q[0], q[1], z]));
        ring.extend(inner.iter().rev().map(|q| [q[0], q[1], z]));
        ring
    };
    b.part(&["hull"], WOOD);
    let mut secs = vec![section(0.0, true), section(0.025, true)];
    let m = 13;
    for i in 0..=m {
        secs.push(section(0.027 + 0.898 * i as f32 / m as f32, false));
    }
    secs.push(section(0.928, true));
    secs.push(section(1.0, true));
    let v0 = b.mark();
    b.loft(&secs);
    b.shade_since(v0, &|q| {
        // Dark inside, near the floor.
        let t = (q[2] + 1.5) / 3.0;
        let inside = q[0].abs() < 0.9 * beam(t) && q[1] < rail(t) - 0.02 && q[1] > keel(t) + 0.05;
        if inside {
            0.72
        } else {
            1.0
        }
    });
    // Rails, just outside the gunwales, and a stem post.
    b.part(&["gunwales"], WOOD_DARK);
    let n = 12;
    for s in [-1.0f32, 1.0] {
        let secs: Vec<Vec<P3>> = (0..=n)
            .map(|i| {
                let t = 0.004 + 0.985 * i as f32 / n as f32;
                let (w, g, z) = (beam(t), rail(t), zs(t));
                [
                    [w - 0.05, g - 0.028],
                    [w + 0.018, g - 0.028],
                    [w + 0.028, g - 0.01],
                    [w + 0.018, g + 0.022],
                    [w - 0.05, g + 0.022],
                ]
                .iter()
                .map(|q: &[f32; 2]| [s * q[0].max(0.004), q[1] + 0.0004 * s, z])
                .collect()
            })
            .collect();
        b.loft(&secs);
    }
    let bow = zs(1.0);
    b.post(&[
        ([0.0, keel(0.9), bow - 0.17], [0.03, 0.03]),
        ([0.0, keel(1.0) + 0.02, bow - 0.02], [0.032, 0.035]),
        ([0.0, rail(1.0) + 0.08, bow + 0.015], [0.036, 0.04]),
    ]);
    b.part(&["seats"], WOOD);
    for t in [0.16, 0.45, 0.72] {
        let (z, y) = (zs(t), 0.32 + 0.1 * (t - 0.42) * (t - 0.42));
        let w = beam(t - 0.02).min(beam(t + 0.05)) - 0.035;
        b.cuboid([-w, y, z - 0.1], [w, y + 0.035, z + 0.1]);
    }
    // Oars: a shaft and a flat blade in one piece, resting on the seats.
    b.part(&["oars"], WOOD);
    for s in [-1.0f32, 1.0] {
        let x = 0.2 * s;
        let secs: Vec<Vec<P3>> = [
            (-1.12f32, 0.02f32, 0.02f32),
            (-0.98, 0.024, 0.024),
            (-0.94, 0.018, 0.018),
            (0.42, 0.018, 0.018),
            (0.52, 0.05, 0.014),
            (0.62, 0.066, 0.01),
            (0.92, 0.07, 0.008),
            (0.96, 0.055, 0.007),
        ]
        .iter()
        .map(|&(z, rx, ry)| {
            let o = x + 0.05 * s * (z / 1.0);
            (0..8)
                .map(|j| {
                    let (sn, c) = sincos(TAU * j as f32 / 8.0);
                    [o + rx * sn, 0.385 + ry * c, z]
                })
                .collect()
        })
        .collect();
        b.loft(&secs);
    }
    let k = b.fill_box_since(vm, fm, size);
    b.scale_uvs(fm..b.face_mark(), [k[2], 0.5 * (k[0] + k[1])]);
    Ok(())
}

/// Market stall, its counter facing +Z: four posts, a planked counter with
/// a skirt, a striped sloping awning with a scalloped edge, and two trays
/// of goods. Tags: `posts`, `counter`, `awning`, `goods`.
pub(crate) fn market_stall(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let size = size_of(AssetKind::MarketStall, p);
    let mut rng = Rng::new(p.seed.unwrap_or(0), 0x7374_616c);
    let (vm, fm) = (b.mark(), b.face_mark());
    // Built 2.2 x 2.3 x 1.6, then scaled.
    b.bevel = 0.012;
    let (hx, zb, zf) = (0.98f32, -0.66f32, 0.42f32);
    b.part(&["posts"], WOOD_DARK);
    let (yb, yf) = (2.2, 1.86);
    for x in [-hx, hx] {
        b.post(&[
            ([x, 0.0, zb], [0.045, 0.045]),
            ([x, yb, zb], [0.045, 0.045]),
        ]);
        b.post(&[
            ([x, 0.0, zf], [0.045, 0.045]),
            ([x, yf, zf], [0.045, 0.045]),
        ]);
        // Rafter and a brace.
        b.beam(
            [x, yb - 0.045, zb - 0.02],
            [x, yf - 0.035, zf + 0.03],
            [0.0, 1.0, 0.0],
            0.035,
            0.03,
        );
        b.beam(
            [x, yf - 0.36, zf - 0.01],
            [x, yf + 0.06, zf - 0.34],
            [0.0, 1.0, 0.0],
            0.022,
            0.022,
        );
    }
    b.cuboid([-hx, yb - 0.05, zb - 0.03], [hx, yb + 0.03, zb + 0.03]);
    b.cuboid([-hx, yf - 0.06, zf - 0.03], [hx, yf + 0.0185, zf + 0.03]);
    b.part(&["counter"], WOOD);
    let (y, z0, z1) = (0.86, -0.12, 0.6);
    for i in 0..4 {
        let z = |k: f32| z0 + (z1 - z0) * k / 4.0;
        b.cuboid(
            [-1.06, y, z(i as f32 + 0.012)],
            [1.06, y + 0.045, z(i as f32 + 0.988)],
        );
    }
    // Battens under the counter's boards, from the back rail to the front.
    for x in [-0.7, 0.7] {
        if b.far {
            break;
        }
        b.cuboid([x - 0.03, y - 0.05, -0.07], [x + 0.03, y + 0.008, 0.51]);
    }
    // Upright boards down the front, a rail behind them.
    let n = 9;
    for i in 0..n {
        let x = |k: f32| -1.0 + 2.0 * k / n as f32;
        let lift = 0.02 * rng.unit();
        b.cuboid(
            [x(i as f32 + 0.015), 0.05 + lift, 0.5],
            [x(i as f32 + 0.985), y + 0.01, 0.53],
        );
    }
    if !b.far {
        b.cuboid([-0.99, 0.3, 0.44], [0.99, 0.37, 0.505]);
    }
    b.cuboid([-0.98, y - 0.07, -0.08], [0.98, y + 0.01, -0.04]);
    for x in [-0.9, 0.9] {
        b.cuboid([x - 0.03, 0.0, -0.09], [x + 0.03, y - 0.01, -0.03]);
    }
    // The awning: stripes side by side, each bent over the front edge into
    // a rounded scallop.
    let stripes = 9;
    let top = |z: f32| yb + 0.05 - (yb - yf) * (z - zb) / (zf - zb);
    for i in 0..stripes {
        b.part(&["awning"], if i % 2 == 0 { CANVAS_RED } else { CANVAS });
        let x = |k: f32| -1.1 + 2.2 * k / stripes as f32;
        let (x0, x1) = (x(i as f32 + 0.002), x(i as f32 + 0.998));
        let (z_back, z_front) = (zb - 0.13, zf + 0.44);
        let th = 0.014;
        let (cx, half) = (0.5 * (x0 + x1), 0.5 * (x1 - x0));
        // Rows of `[x0, x1]` strips: back, middle (sagging), front, hem.
        let zm = 0.5 * (z_back + z_front);
        let ym = top(zm) - 0.035;
        let yh = top(z_front);
        let rows: [(f32, f32, f32, f32, f32); 6] = [
            // y, z, half width, normal y, normal z.
            (top(z_back), z_back, 1.0, 1.0, 0.0),
            (ym, zm, 1.0, 1.0, 0.3),
            (yh, z_front, 1.0, 0.7, 0.7),
            (yh - 0.13, z_front + 0.012, 1.0, 0.0, 1.0),
            (yh - 0.185, z_front + 0.016, 0.8, 0.0, 1.0),
            (yh - 0.21, z_front + 0.018, 0.4, 0.0, 1.0),
        ];
        let simple = [
            rows[0],
            rows[2],
            (yh - 0.15, z_front + 0.012, 1.0, 0.0, 1.0),
            (yh - 0.205, z_front + 0.018, 0.5, 0.0, 1.0),
        ];
        let rows = if b.far { &simple[..] } else { &rows[..] };
        let secs: Vec<Vec<P3>> = rows
            .iter()
            .map(|&(y, z, k, ny, nz)| {
                let w = half * k;
                vec![
                    [cx - w, y, z],
                    [cx + w, y, z],
                    [cx + w, y - th * ny, z - th * nz],
                    [cx - w, y - th * ny, z - th * nz],
                ]
            })
            .collect();
        b.loft(&secs);
    }
    // Goods: two shallow trays, heaped.
    for (side, mat) in [(-1.0f32, FRUIT), (1.0, GREENS)] {
        b.part(&["goods"], WOOD);
        let (cx, cz) = (0.5 * side, 0.22);
        let (w, l, y0) = (0.33, 0.2, y + 0.04);
        b.cuboid([cx - w, y0, cz - l], [cx + w, y0 + 0.03, cz + l]);
        for s in [-1.0f32, 1.0] {
            b.cuboid(
                [cx - w - 0.012, y0 + 0.002, cz + s * l - 0.013],
                [cx + w + 0.012, y0 + 0.12, cz + s * l + 0.013],
            );
            b.cuboid(
                [cx + s * w - 0.013, y0 + 0.003, cz - l],
                [cx + s * w + 0.013, y0 + 0.117, cz + l],
            );
        }
        b.part(&["goods"], mat);
        for i in 0..12 {
            let (gx, gz) = ((i % 4) as f32 - 1.5, (i / 4) as f32 - 1.0);
            let r = rng.range(0.066, 0.078);
            let c = [
                cx + 0.155 * gx + rng.range(-0.01, 0.01),
                y0 + 0.08 + rng.range(0.0, 0.008) - 0.012 * (gx * gx + gz * gz),
                cz + 0.125 * gz + rng.range(-0.01, 0.01),
            ];
            let f0 = b.face_mark();
            blob(b, &mut rng, c, [r, 0.92 * r, r], 1, 0.02, None);
            b.tone_since(f0, rng.range(0.75, 1.0));
        }
    }
    b.fill_box_since(vm, fm, size);
    Ok(())
}

/// Well: a ring of stone blocks in courses, a coping of flat stones, water
/// inside, two posts with a windlass, crank, rope and bucket, under a small
/// tiled roof. Tags: `stones`, `water`, `posts`, `windlass`, `bucket`,
/// `roof`.
pub(crate) fn well(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let size = size_of(AssetKind::Well, p);
    let mut rng = Rng::new(p.seed.unwrap_or(0), 0x7765_6c6c);
    let seg = p.segments.unwrap_or(DEF_SEGMENTS);
    let (vm, fm) = (b.mark(), b.face_mark());
    // Built 1.6 x 2.2 x 1.6, then scaled.
    b.bevel = 0.012;
    b.part(&["stones"], STONE);
    if b.far {
        far_well_stones(b, &mut rng);
    }
    // One curved block between two angles.
    let block = |b: &mut Builder, a0: f32, a1: f32, r0: f32, r1: f32, y0: f32, y1: f32, c: f32| {
        let am = 0.5 * (a0 + a1);
        let ring = |y: f32, c: f32| -> Vec<P3> {
            let e = c / r1;
            [
                (a0 + e, r1 - c),
                (am, r1 - 0.3 * c),
                (a1 - e, r1 - c),
                (a1 - e, r0 + c),
                (am, r0 + c),
                (a0 + e, r0 + c),
            ]
            .iter()
            .map(|&(a, r)| {
                let (s, co) = sincos(a);
                [r * s, y, r * co]
            })
            .collect()
        };
        b.loft(&[
            ring(y0, c),
            ring(y0 + c, 0.0),
            ring(y1 - c, 0.0),
            ring(y1, c),
        ]);
    };
    let courses = if b.far { 0 } else { 4 };
    let n = 11;
    for j in 0..courses {
        let y = |k: f32| 0.68 * k / courses as f32;
        for i in 0..n {
            let a = |k: f32| TAU * (k + 0.5 * (j % 2) as f32) / n as f32;
            let r1 = 0.66 + rng.range(-0.012, 0.02);
            let f0 = b.face_mark();
            block(
                b,
                a(i as f32) + 0.008,
                a(i as f32 + 1.0) - 0.008,
                0.47,
                r1,
                (y(j as f32) - 0.005).max(0.0),
                y(j as f32 + 1.0),
                0.016,
            );
            b.tone_since(f0, rng.range(0.7, 1.0));
        }
    }
    for i in 0..if b.far { 0 } else { 9 } {
        let a = |k: f32| TAU * k / 9.0;
        let f0 = b.face_mark();
        block(
            b,
            a(i as f32) + 0.007,
            a(i as f32 + 1.0) - 0.007,
            0.43,
            0.73,
            0.674,
            0.78,
            0.016,
        );
        b.tone_since(f0, rng.range(0.85, 1.0));
    }
    if !b.far {
        b.part(&["water"], WATER);
        b.lathe(
            &[[0.482, 0.3], [0.482, 0.42]],
            seg,
            false,
            0.0,
            0.0,
            1.0,
            1.0,
        );
    }
    b.part(&["posts"], WOOD_DARK);
    let px = 0.56;
    for x in [-px, px] {
        b.post(&[
            ([x, 0.76, 0.0], [0.055, 0.055]),
            ([x, 2.065, 0.0], [0.05, 0.05]),
        ]);
        // Braces up to the roof's edges.
        for s in [-1.0f32, 1.0] {
            b.beam(
                [x, 1.5, 0.03 * s],
                [x, 1.76, 0.36 * s],
                [1.0, 0.0, 0.0],
                0.025,
                0.025,
            );
        }
    }
    b.part(&["windlass"], WOOD);
    b.tube(
        &[[-px - 0.03, 1.3, 0.0], [px + 0.09, 1.3, 0.0]],
        &[0.055, 0.055],
        if b.far { 6 } else { 10 },
        [0.0, 0.0, 1.0],
    );
    b.part(&["windlass"], METAL);
    let cx = px + 0.1;
    if b.far {
        let crank = [
            [cx - 0.05, 1.3, 0.0],
            [cx + 0.03, 1.29, 0.01],
            [cx + 0.04, 1.12, 0.105],
            [cx + 0.13, 1.115, 0.11],
        ];
        b.tube(&crank, &[0.021; 4], 3, norm_side());
        b.part(&["windlass"], ROPE);
        let m = b.mark();
        let wound = [[0.078, 0.0], [0.078, 0.19]];
        b.lathe(&wound, 6, false, 0.0, 0.0, 1.0, 1.0);
        b.map_from(m, &|q| [0.1 - q[1], 1.3 + q[0], q[2]]);
        let rope = [[0.0, 1.3, 0.07], [0.0, 1.12, 0.07]];
        b.tube(&rope, &[0.014; 2], 3, [0.0, 0.0, 1.0]);
        b.part(&["bucket"], METAL);
        let grip = arc([0.0, 0.99, 0.07], [0.115, 0.14], 0.0, PI, 4);
        b.tube(&grip, &[0.011; 5], 3, [0.0, 0.0, 1.0]);
        b.part(&["bucket"], WOOD);
        let pail = [[0.098, 0.79], [0.127, 1.0], [0.108, 1.0], [0.085, 0.83]];
        b.lathe(&pail, 8, false, 0.0, 0.07, 1.0, 1.0);
        well_roof(b);
        b.fill_box_since(vm, fm, size);
        return Ok(());
    }
    b.tube(
        &[
            [cx - 0.05, 1.3, 0.0],
            [cx + 0.01, 1.3, 0.0],
            [cx + 0.025, 1.285, 0.012],
            [cx + 0.03, 1.13, 0.1],
            [cx + 0.045, 1.115, 0.11],
            [cx + 0.13, 1.115, 0.11],
        ],
        &[0.017; 6],
        6,
        norm_side(),
    );
    b.part(&["windlass"], ROPE);
    // Rope wound on the drum, then down to the bucket.
    let wound: Vec<[f32; 2]> = (0..6)
        .flat_map(|i| {
            let y = i as f32 * 0.032;
            [[0.066, y], [0.08, y + 0.016]]
        })
        .chain([[0.066, 0.192], [0.045, 0.19], [0.045, 0.002]])
        .collect();
    let m = b.mark();
    b.lathe(&wound, 10, true, 0.0, 0.0, 1.0, 1.0);
    b.map_from(m, &|q| [0.1 - q[1], 1.3 + q[0], q[2]]);
    b.tube(
        &[[0.0, 1.3, 0.07], [0.0, 1.12, 0.07]],
        &[0.011, 0.011],
        6,
        [0.0, 0.0, 1.0],
    );
    b.part(&["bucket"], METAL);
    let grip = arc([0.0, 0.99, 0.07], [0.115, 0.14], 0.0, PI, 10);
    b.tube(&grip, &[0.008; 11], 5, [0.0, 0.0, 1.0]);
    b.part(&["bucket"], WOOD);
    b.lathe(
        &[[0.095, 0.79], [0.125, 1.0], [0.108, 1.0], [0.085, 0.83]],
        14,
        false,
        0.0,
        0.07,
        1.0,
        1.0,
    );
    b.part(&["bucket"], METAL);
    for (y, r) in [(0.825, 0.1), (0.95, 0.118)] {
        b.lathe(
            &[
                [r - 0.01, y],
                [r + 0.005, y],
                [r + 0.009, y + 0.025],
                [r - 0.006, y + 0.025],
            ],
            14,
            true,
            0.0,
            0.07,
            1.0,
            1.0,
        );
    }
    well_roof(b);
    b.fill_box_since(vm, fm, size);
    Ok(())
}

/// The far version's ring of stones, in one piece: a side is half a block,
/// so that the courses are still laid in bond. The water closes it.
fn far_well_stones(b: &mut Builder, rng: &mut Rng) {
    let prof = [
        [0.66, 0.0],
        [0.664, 0.17],
        [0.664, 0.34],
        [0.664, 0.51],
        [0.664, 0.677],
        [0.73, 0.677],
        [0.73, 0.78],
        [0.43, 0.78],
        [0.46, 0.42],
    ];
    let tones: Vec<f32> = (0..53).map(|_| rng.unit()).collect();
    let f0 = b.face_mark();
    b.lathe(&prof, 22, false, 0.0, 0.0, 1.0, 1.0);
    b.tone_by(f0, &|f| match (f / 22, f % 22) {
        (j @ 0..=3, s) => 0.7 + 0.3 * tones[11 * j + (s + 22 - j % 2) % 22 / 2],
        (4..=7, s) => 0.85 + 0.15 * tones[44 + (2 * s + 1) * 9 / 44],
        _ => 1.0,
    });
    b.dress(f0 + 8 * 22 + 1, &["water"], WATER);
}

/// The well's roof and its two beams.
fn well_roof(b: &mut Builder) {
    b.part(&["roof"], ROOF);
    let f0 = b.face_mark();
    let (rx, rz, ye, yr, t) = (0.8, 0.62, 1.7, 2.17, 0.05);
    b.prism_x(
        &[
            [rz, ye - t],
            [rz, ye],
            [0.0, yr],
            [-rz, ye],
            [-rz, ye - t],
            [0.0, yr - 1.3 * t],
        ],
        Some(&[&[0, 1, 2, 5], &[2, 3, 4, 5]]),
        -rx,
        rx,
    );
    b.slope_uvs_since(f0);
    b.part(&["roof"], WOOD_DARK);
    b.beam(
        [-0.99 * rx, 2.175, 0.0],
        [0.99 * rx, 2.175, 0.0],
        [0.0, 1.0, 0.0],
        0.025,
        0.04,
    );
    b.beam(
        [-0.95 * rx, 2.07, 0.0],
        [0.95 * rx, 2.07, 0.0],
        [0.0, 1.0, 0.0],
        0.035,
        0.03,
    );
}

/// A side vector no segment of the crank is parallel to.
fn norm_side() -> P3 {
    [0.0, 0.6, 0.8]
}
