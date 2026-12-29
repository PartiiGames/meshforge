//! Hand-held items: potion bottle, sword, axe, shield.

use super::build::sincos;
use super::containers::METAL;
use super::furniture::WOOD;
use super::{
    err, size_of, AssetKind, AssetMaterial, AssetParams, AssetShape, Builder, DEF_SEGMENTS,
};
use crate::ops::ShapeError;
use std::f32::consts::TAU;

pub(super) const BOTTLE_GLASS: AssetMaterial = AssetMaterial {
    name: "bottle_glass",
    color: [0.09, 0.27, 0.24, 0.34],
    metallic: 0.0,
    roughness: 0.05,
    emissive: None,
};
pub(super) const POTION: AssetMaterial = AssetMaterial {
    name: "potion",
    color: [0.30, 0.012, 0.40, 1.0],
    metallic: 0.0,
    roughness: 0.2,
    emissive: Some([0.05, 0.002, 0.07]),
};
/// [`BOTTLE_GLASS`] and [`POTION`] in the flat look.
pub(super) const BOTTLE_GLASS_FLAT: AssetMaterial = AssetMaterial {
    color: [0.75, 0.9, 0.95, 0.35],
    ..BOTTLE_GLASS
};
pub(super) const POTION_FLAT: AssetMaterial = AssetMaterial {
    color: [0.6, 0.08, 0.7, 1.0],
    emissive: Some([0.25, 0.02, 0.3]),
    ..POTION
};
pub(super) const STEEL: AssetMaterial = AssetMaterial {
    name: "steel",
    color: [0.62, 0.64, 0.67, 1.0],
    metallic: 0.9,
    roughness: 0.3,
    emissive: None,
};
pub(super) const CORK: AssetMaterial = AssetMaterial {
    name: "cork",
    color: [0.55, 0.38, 0.22, 1.0],
    metallic: 0.0,
    roughness: 0.9,
    emissive: None,
};
pub(super) const LEATHER: AssetMaterial = AssetMaterial {
    name: "leather",
    color: [0.25, 0.13, 0.07, 1.0],
    metallic: 0.0,
    roughness: 0.7,
    emissive: None,
};

/// A potion bottle's `fill`.
pub(super) fn fill_of(p: &AssetParams) -> Result<f32, ShapeError> {
    let fill = p.fill.unwrap_or(0.7);
    if !(fill.is_finite() && (fill == 0.0 || (0.05..=1.0).contains(&fill))) {
        return Err(err(
            "fill",
            format!("must be 0 or 0.05..=1, got {fill}"),
            "number: 0 (empty) or 0.05 <= fill <= 1 (share of the body)",
            "0.7 (the default) is a full-looking potion",
        ));
    }
    Ok(fill)
}

/// Potion bottle: a round glass body with a neck and lip (`bottle_glass`
/// is see-through: alpha 0.35), the liquid inside it up to `fill` of the
/// body, and a cork reaching the top. Tags: `bottle`, `liquid`, `cork`.
pub(crate) fn potion_bottle(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let [w, h, d] = size_of(AssetKind::PotionBottle, p);
    let fill = fill_of(p)?;
    let seg = p.segments.unwrap_or(DEF_SEGMENTS);
    let (sx, sz) = (0.5 * w, 0.5 * d);
    // [radius (1 = widest), height share].
    const BODY: [[f32; 2]; 7] = [
        [0.45, 0.0],
        [0.8, 0.04],
        [0.97, 0.14],
        [1.0, 0.27],
        [0.95, 0.4],
        [0.75, 0.52],
        [0.42, 0.6],
    ];
    const NECK: [[f32; 2]; 5] = [
        [0.3, 0.65],
        [0.3, 0.78],
        [0.4, 0.79],
        [0.4, 0.84],
        [0.3, 0.85],
    ];
    let prof: Vec<[f32; 2]> = BODY
        .iter()
        .chain(NECK.iter())
        .map(|q| [q[0], q[1] * h])
        .collect();
    let look = |b: &Builder, t, flat| if b.textured { t } else { flat };
    let mat = look(b, BOTTLE_GLASS, BOTTLE_GLASS_FLAT);
    b.part(&["bottle"], mat);
    b.lathe(&prof, seg, false, 0.0, 0.0, sx, sz);
    if fill > 0.0 {
        // The body, a little smaller and raised off the bottom, cut at
        // the level.
        let inner: Vec<[f32; 2]> = BODY
            .iter()
            .map(|q| [0.86 * q[0], (0.03 + 0.95 * q[1]) * h])
            .collect();
        let (y0, y1) = (inner[0][1], inner[inner.len() - 1][1]);
        let level = y0 + fill * (y1 - y0);
        let mut liq = vec![inner[0]];
        for win in inner.windows(2) {
            let (a, c) = (win[0], win[1]);
            if c[1] < level {
                liq.push(c);
            } else {
                let t = (level - a[1]) / (c[1] - a[1]);
                liq.push([a[0] + (c[0] - a[0]) * t, level]);
                break;
            }
        }
        let mat = look(b, POTION, POTION_FLAT);
        b.part(&["liquid"], mat);
        let m = b.mark();
        b.lathe(&liq, seg, false, 0.0, 0.0, sx, sz);
        // Deeper towards the bottom.
        b.shade_since(m, &|q| 0.45 + 0.55 * ((q[1] - y0) / (level - y0)).sqrt());
    }
    // A cord around the neck: three turns, tagged with the bottle.
    b.part(&["bottle"], LEATHER);
    let turn: Vec<[f32; 2]> = (0..3)
        .flat_map(|i| {
            let y = |k: f32| (0.655 + 0.02 * (i as f32 + k)) * h;
            [[0.31, y(0.08)], [0.35, y(0.5)], [0.31, y(0.92)]]
        })
        .chain([[0.283, 0.71 * h], [0.283, 0.66 * h]])
        .collect();
    b.lathe(&turn, seg.min(24), true, 0.0, 0.0, sx, sz);
    b.part(&["cork"], CORK);
    b.lathe(
        &[
            // Down past the cord: the neck is stopped, not hollow.
            [0.27, 0.645 * h],
            [0.27, 0.8 * h],
            [0.28, 0.93 * h],
            [0.32, 0.97 * h],
            [0.29, h],
        ],
        seg,
        false,
        0.0,
        0.0,
        sx,
        sz,
    );
    Ok(())
}

/// Sword standing on its pommel, blade up (+Y), flat facing +Z: a
/// diamond-section blade tapering to a point at the top, a cross guard
/// spanning the size's width and depth, a leather grip and a round
/// pommel. Tags: `blade`, `guard`, `grip`, `pommel`.
pub(crate) fn sword(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let [w, h, d] = size_of(AssetKind::Sword, p);
    let seg = p.segments.unwrap_or(DEF_SEGMENTS);
    let (hx, hz) = (0.5 * w, 0.5 * d);
    let pr = (0.45 * d).min(0.4 * w).min(0.04 * h);
    let ph = 0.06 * h;
    b.part(&["pommel"], METAL);
    b.lathe(
        &[
            [0.5 * pr, 0.0],
            [0.95 * pr, 0.3 * ph],
            [pr, 0.5 * ph],
            [0.95 * pr, 0.7 * ph],
            [0.5 * pr, ph],
        ],
        seg,
        false,
        0.0,
        0.0,
        1.0,
        1.0,
    );
    let (g0, gh) = (0.25 * h, 0.035 * h);
    let (y0, y1) = (0.75 * ph, g0 + 0.4 * gh);
    sword_grip(b, 0.7 * pr, y0, y1, seg);
    sword_guard(b, [hx, hz], g0 + 0.5 * gh, gh);
    // Blade: ground edges beside a raised middle with a groove (fuller)
    // that runs out before the point.
    let (bw, bt) = (0.14 * w, 0.17 * d);
    let y0 = g0 + 0.5 * gh;
    let tip = (3.2 * bw).min(0.2 * (h - y0));
    let y1 = h - tip;
    let yf = y0 + 0.68 * (y1 - y0);
    let ring = |y: f32, k: f32, groove: f32| -> Vec<[f32; 3]> {
        let (bw, bt) = (k * bw, k * bt);
        let g = bt * (1.0 - 0.5 * groove);
        [
            [1.0, 0.0],
            [0.56, 1.0],
            [0.16, 2.0],
            [-0.16, 2.0],
            [-0.56, 1.0],
            [-1.0, 0.0],
            [-0.56, -1.0],
            [-0.16, -2.0],
            [0.16, -2.0],
            [0.56, -1.0],
        ]
        .iter()
        .map(|q: &[f32; 2]| {
            let z = if q[1].abs() > 1.5 {
                g * q[1].signum()
            } else {
                bt * q[1]
            };
            [q[0] * bw, y, z]
        })
        .collect()
    };
    let rings = [
        ring(y0, 1.0, 1.0),
        ring(yf, 0.88, 1.0),
        ring(yf + 0.12 * (y1 - y0), 0.86, 0.0),
        ring(y1, 0.8, 0.0),
    ];
    let mut pts = rings.concat();
    pts.push([0.0, h, 0.0]);
    let mut faces: Vec<Vec<u32>> = vec![(0..10).rev().collect()];
    for i in 0..10u32 {
        let j = (i + 1) % 10;
        for r in 0..3u32 {
            faces.push(vec![
                r * 10 + i,
                r * 10 + j,
                r * 10 + 10 + j,
                r * 10 + 10 + i,
            ]);
        }
        faces.push(vec![30 + i, 30 + j, 40]);
    }
    let refs: Vec<&[u32]> = faces.iter().map(|f| f.as_slice()).collect();
    let edge = if b.textured { STEEL } else { METAL };
    b.part(&["blade"], edge);
    let f0 = b.face_mark();
    b.solid(&pts, &refs);
    // Ground lengthwise: the scratches run along the blade.
    b.turn_uvs(f0..b.face_mark());
    Ok(())
}

/// A sword's leather grip about the y axis from `y0` to `y1`, radius `gr`.
pub(super) fn sword_grip(b: &mut Builder, gr: f32, y0: f32, y1: f32, seg: u32) {
    // The grip: leather wound around it, a ridge that climbs in a spiral.
    b.part(&["grip"], LEATHER);
    let n = (seg / 2).clamp(6, 16);
    let turns = ((y1 - y0) / (1.1 * gr)).round().clamp(3.0, 9.0);
    let rows = turns as u32 * 4;
    let secs: Vec<Vec<[f32; 3]>> = (0..=rows)
        .map(|i| {
            let t = i as f32 / rows as f32;
            // A little fuller in the middle.
            let r = gr * (0.88 + 0.12 * 4.0 * t * (1.0 - t));
            (0..n)
                .map(|j| {
                    let a = j as f32 / n as f32;
                    let x = t * turns + a;
                    let ridge = (2.0 * (x - x.floor()) - 1.0).abs();
                    let k = r * (1.0 - 0.2 * ridge * ridge);
                    let (s, c) = sincos(TAU * a);
                    [k * s, y0 + t * (y1 - y0), k * c]
                })
                .collect()
        })
        .collect();
    b.loft(&secs);
}

/// A sword's cross guard, half extents `hx` and `hz`, at the height `yg`.
fn sword_guard(b: &mut Builder, [hx, hz]: [f32; 2], yg: f32, gh: f32) {
    // The guard: a block around the blade, arms drooping towards the point
    // and swelling at their ends.
    b.part(&["guard"], METAL);
    let secs: Vec<Vec<[f32; 3]>> = [
        (-1.0f32, 0.36f32, 0.6f32),
        (-0.96, 0.5, 0.82),
        (-0.86, 0.5, 0.82),
        (-0.78, 0.3, 0.5),
        (-0.3, 0.36, 0.62),
        (-0.2, 0.5, 1.0),
        (0.2, 0.5, 1.0),
        (0.3, 0.36, 0.62),
        (0.78, 0.3, 0.5),
        (0.86, 0.5, 0.82),
        (0.96, 0.5, 0.82),
        (1.0, 0.36, 0.6),
    ]
    .iter()
    .map(|&(x, a, c)| {
        let (y, a, c) = (yg + 0.55 * gh * x * x, a * gh, c * hz);
        let k = 0.4;
        [
            [-1.0, -k],
            [-1.0, k],
            [-k, 1.0],
            [k, 1.0],
            [1.0, k],
            [1.0, -k],
            [k, -1.0],
            [-k, -1.0],
        ]
        .iter()
        .map(|q: &[f32; 2]| [x * hx, y + q[0] * a, q[1] * c])
        .collect()
    })
    .collect();
    b.loft(&secs);
}

/// An axe's handle about `x = xh` up to the height `h`, `t` thick, half as
/// deep as `hzh`, with its leather and the wedge in the eye of a head `he` high.
pub(super) fn axe_handle(
    b: &mut Builder,
    [xh, t, hzh, h, he]: [f32; 5],
    double: bool,
    wedge: AssetMaterial,
) {
    // The handle: oval, swelling at the grip and curving forward a little.
    b.part(&["handle"], WOOD);
    let top = h - 0.02 * he;
    // (Only the axe of today has a far version.)
    let far = b.far;
    let n = if far { 6 } else { 10 };
    let secs: Vec<Vec<[f32; 3]>> = [
        (0.0f32, 0.42f32, 0.25f32),
        (0.02, 0.5, 0.28),
        (0.1, 0.44, 0.1),
        (0.3, 0.36, -0.14),
        (0.55, 0.36, -0.12),
        (0.8, 0.4, 0.0),
        (1.0, 0.36, 0.0),
    ]
    .iter()
    .enumerate()
    .filter(|(i, _)| !far || i % 2 == 0)
    .map(|(_, &(u, k, o))| {
        let o = if double { 0.0 } else { o };
        (0..n)
            .map(|j| {
                let (s, c) = sincos(TAU * j as f32 / n as f32);
                [xh + t * (o + k * s), u * top, hzh * (k / 0.5).min(1.0) * c]
            })
            .collect()
    })
    .collect();
    b.loft(&secs);
    // Leather wound around the grip.
    b.part(&["handle"], LEATHER);
    let oval = |y: f32, k: f32| -> Vec<[f32; 3]> {
        let u = y / top;
        let o = if double {
            0.0
        } else {
            0.1 - 0.24 * (u - 0.1) / 0.2
        };
        (0..n)
            .map(|j| {
                let (s, c) = sincos(TAU * j as f32 / n as f32);
                [xh + t * (o + k * s), y, hzh * (k / 0.5) * c]
            })
            .collect()
    };
    let wrap: Vec<Vec<[f32; 3]>> = (0..=8)
        .map(|i| {
            let k = if i % 2 == 0 { 0.44 } else { 0.5 };
            oval((0.11 + 0.17 * i as f32 / 8.0) * top, k)
        })
        .collect();
    if far {
        b.loft(&[oval(0.11 * top, 0.5), oval(0.28 * top, 0.5)]);
        return;
    }
    b.loft(&wrap);
    // A steel wedge spreads the handle in the eye.
    b.part(&["head"], wedge);
    b.cuboid(
        [xh - 0.24 * t, h - 0.2 * he, -0.16 * hzh],
        [xh + 0.24 * t, h, 0.16 * hzh],
    );
}

/// Half an axe head along x, from the middle of the eye at `x0` to the
/// cutting edge at `x1`: cheeks thinning from `t` to a curved edge that
/// flares downwards, the ground edge a shell of its own in bright steel.
/// `y(u)` gives the bottom and top at share `u` of the way.
fn head(b: &mut Builder, x0: f32, x1: f32, t: f32, y: impl Fn(f32) -> (f32, f32)) {
    let section = |u: f32, thick: f32| -> Vec<[f32; 3]> {
        let (lo, hi) = y(u);
        let rows = 6;
        let at = |i: usize, s: f32| {
            let v = i as f32 / rows as f32;
            // The edge is an arc: its ends lie behind its middle.
            let q = 2.0 * v - 1.0;
            let x = x0 + (x1 - x0) * (u - 0.13 * q * q * u * u);
            let k = if i == 0 || i == rows { 0.62 } else { 1.0 };
            [x, lo + (hi - lo) * v, s * k * thick]
        };
        let mut ring: Vec<[f32; 3]> = (0..=rows).map(|i| at(i, 1.0)).collect();
        ring.extend((0..=rows).rev().map(|i| at(i, -1.0)));
        ring
    };
    b.part(&["head"], METAL);
    let f0 = b.face_mark();
    b.loft(&[
        section(0.0, 0.86 * t),
        section(0.03, t),
        section(0.18, 0.98 * t),
        section(0.32, 0.68 * t),
        section(0.46, 0.5 * t),
        section(0.65, 0.42 * t),
        section(0.84, 0.36 * t),
    ]);
    b.box_uvs(f0..b.face_mark());
    let edge = if b.textured { STEEL } else { METAL };
    b.part(&["head"], edge);
    let f0 = b.face_mark();
    b.loft(&[
        section(0.8, 0.3 * t),
        section(0.86, 0.33 * t),
        section(1.0, 0.05 * t),
    ]);
    b.box_uvs(f0..b.face_mark());
}

/// Axe standing on its handle, head at the top: a single head (butt at
/// -X, edge at +X, the handle near the butt) or a `double` one (an edge on
/// each side, the handle in the middle). The head flares down towards its
/// edges and thins to them. Tags: `handle`, `head`.
pub(crate) fn axe(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let [w, h, d] = size_of(AssetKind::Axe, p);
    let double = p.double.unwrap_or(false);
    let (hx, hz) = (0.5 * w, 0.5 * d);
    let t = (0.155 * w).min(0.06 * h).min(0.9 * d);
    let hzh = (0.42 * t).min(0.42 * d);
    let he = (0.18 * h).min(0.9 * w);
    let hb = (0.29 * h).min(1.2 * w).max(he);
    let xh = if double { 0.0 } else { -hx + 0.85 * t };
    let edge = if b.textured { STEEL } else { METAL };
    axe_handle(b, [xh, t, hzh, h, he], double, edge);
    // The blade: level by the eye, flaring to `hb` high at the edge.
    let y = |u: f32| {
        let k = ((u - 0.24) / 0.76).max(0.0);
        let k = k * k * (3.0 - 2.0 * k);
        (
            h - 0.95 * he - (hb - 0.95 * he) * k,
            h - 0.16 * he * (1.0 - k),
        )
    };
    if double {
        head(b, -0.004 * hx, -hx, hz, y);
        head(b, 0.004 * hx, hx, 0.985 * hz, y);
    } else {
        // One piece, from the poll behind the eye to the edge.
        head(b, -hx, hx, hz, y);
    }
    Ok(())
}

/// A metal frame along a closed outline (`[x / hx, y / h]` points, counter-
/// clockwise): one band of width `w` inside it from `z0` to `z1`, its front
/// edges chamfered.
fn frame(b: &mut Builder, outline: &[[f32; 2]], hx: f32, h: f32, w: f32, z0: f32, z1: f32) {
    let n = outline.len();
    let p: Vec<[f32; 2]> = outline.iter().map(|q| [q[0] * hx, q[1] * h]).collect();
    // Inward offset at each corner (a mitre).
    let inset = |i: usize, w: f32| {
        let (a, c, e) = (p[(i + n - 1) % n], p[i], p[(i + 1) % n]);
        let nrm = |a: [f32; 2], c: [f32; 2]| {
            let (dx, dy) = (c[0] - a[0], c[1] - a[1]);
            let l = (dx * dx + dy * dy).sqrt();
            [-dy / l, dx / l]
        };
        let (n0, n1) = (nrm(a, c), nrm(c, e));
        let k = w / (1.0 + n0[0] * n1[0] + n0[1] * n1[1]).max(0.4);
        [c[0] + k * (n0[0] + n1[0]), c[1] + k * (n0[1] + n1[1])]
    };
    let ch = (0.25 * w).min(0.3 * (z1 - z0));
    let all = [
        (0.0, z0),
        (0.0, z1 - ch),
        (ch, z1),
        (w - ch, z1),
        (w, z1 - ch),
        (w, z0),
    ];
    let square = [(0.0, z0), (0.0, z1), (w, z1), (w, z0)];
    let sec = if b.far { &square[..] } else { &all[..] };
    let m = sec.len();
    let mut pts = Vec::with_capacity(n * m);
    for i in 0..n {
        for &(o, z) in sec {
            let q = inset(i, o);
            pts.push([q[0], q[1], z]);
        }
    }
    let id = |i: usize, k: usize| ((i % n) * m + k % m) as u32;
    let faces: Vec<Vec<u32>> = (0..n)
        .flat_map(|i| (0..m).map(move |k| (i, k)))
        .map(|(i, k)| vec![id(i, k), id(i + 1, k), id(i + 1, k + 1), id(i, k + 1)])
        .collect();
    let refs: Vec<&[u32]> = faces.iter().map(|f| f.as_slice()).collect();
    b.solid(&pts, &refs);
}

/// Shield standing on its lower edge, facing +Z: a `round` (oval when
/// width and height differ) board with a metal rim, a `heater` (flat top,
/// pointed bottom) or a `rect` board, each with a domed boss reaching the
/// front. Tags: `board`, `boss`, `rim`.
pub(crate) fn shield(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let [w, h, d] = size_of(AssetKind::Shield, p);
    let shape = p.shape.unwrap_or(AssetShape::Round);
    if matches!(shape, AssetShape::Cone | AssetShape::Palm) {
        return Err(err(
            "shape",
            "cone and palm are a tree's shapes",
            "shield shape: round, heater or rect",
            "use \"shape\":\"heater\" for a pointed shield",
        ));
    }
    let seg = p.segments.unwrap_or(DEF_SEGMENTS);
    let (hx, hy, hz) = (0.5 * w, 0.5 * h, 0.5 * d);
    let bt = 0.4 * d;
    // Lathes are built about +Y, then turned so +Y becomes +Z (the round
    // parts face front) and moved up to `yc`.
    let face_front = |b: &mut Builder, mark: usize, yc: f32| {
        b.map_from(mark, &|q| [q[0], yc - q[2], q[1]]);
    };
    let yc = match shape {
        AssetShape::Heater => 0.6 * h,
        _ => hy,
    };
    b.part(&["board"], WOOD);
    match shape {
        AssetShape::Round => {
            let m = b.mark();
            // Boards upright: the disc's x turns up.
            b.plank_disc(0.94 * hy, 0.94 * hx, -hz + 0.1 * bt, -hz + bt, 5, seg);
            b.map_from(m, &|q| [q[2], yc + q[0], q[1]]);
            b.part(&["rim"], METAL);
            let m = b.mark();
            let z1 = -hz + 1.3 * bt;
            let band = [
                [0.87, -hz],
                [0.985, -hz],
                [1.0, -hz + 0.25 * bt],
                [1.0, z1 - 0.3 * bt],
                [0.975, z1],
                [0.89, z1],
                [0.87, z1 - 0.2 * bt],
            ];
            let square = [[0.87, -hz], [1.0, -hz], [0.99, z1], [0.88, z1]];
            // Its chamfer catches the light, where there is room for it.
            let caught = [
                [0.87, -hz],
                [1.0, -hz],
                [1.0, z1 - 0.3 * bt],
                [0.975, z1],
                [0.88, z1],
            ];
            let simple = if seg < 32 { &square[..] } else { &caught[..] };
            b.lathe(
                if b.far { simple } else { &band[..] },
                if b.far { seg.min(16) } else { seg },
                true,
                0.0,
                0.0,
                hx,
                hy,
            );
            face_front(b, m, yc);
        }
        AssetShape::Heater => {
            // The outline on the left, top to point; mirrored on the right.
            const SIDE: [[f32; 2]; 6] = [
                [1.0, 1.0],
                [1.0, 0.6],
                [0.93, 0.43],
                [0.8, 0.3],
                [0.45, 0.12],
                [0.0, 0.0],
            ];
            // Half width at height share `t`.
            let half = |t: f32| {
                for q in SIDE.windows(2) {
                    if t >= q[1][1] {
                        let k = (t - q[1][1]) / (q[0][1] - q[1][1]);
                        return q[1][0] + (q[0][0] - q[1][0]) * k;
                    }
                }
                0.0
            };
            // Upright boards, cut along the outline.
            let n = 4;
            for i in 0..n {
                let x = |k: f32| -0.94 + 1.88 * k / n as f32;
                let (a, c) = (x(i as f32 + 0.008), x(i as f32 + 0.992));
                let mut xs = vec![a];
                xs.extend(
                    [-0.93, -0.8, -0.45, 0.45, 0.8, 0.93]
                        .iter()
                        .filter(|&&q| q > a + 0.02 && q < c - 0.02),
                );
                xs.push(c);
                // Lower outline at `x`: where the half width is |x|.
                let low = |x: f32| {
                    let (mut lo, mut hi) = (0.0f32, 0.62f32);
                    for _ in 0..24 {
                        let m = 0.5 * (lo + hi);
                        if half(m) < x.abs() / 0.95 {
                            lo = m;
                        } else {
                            hi = m;
                        }
                    }
                    0.03 + 0.95 * hi
                };
                let mut prof: Vec<[f32; 2]> = xs.iter().map(|&x| [x * hx, low(x) * h]).collect();
                prof.push([c * hx, 0.97 * h]);
                prof.push([a * hx, 0.97 * h]);
                let f0 = b.face_mark();
                b.prism_z(&prof, None, -hz + 0.1 * bt, -hz + bt);
                b.grain_uvs(f0, [0.0, 1.0, 0.0], b.last_shift());
            }
            b.part(&["rim"], METAL);
            let mut loop_: Vec<[f32; 2]> = SIDE.iter().map(|q| [-q[0], q[1]]).collect();
            loop_.extend(SIDE.iter().rev().skip(1));
            frame(
                b,
                &loop_,
                hx,
                h,
                (0.09 * hx).min(0.09 * h),
                -hz,
                -hz + 1.3 * bt,
            );
        }
        _ => {
            let n = 5;
            for i in 0..n {
                let x = |k: f32| (-0.96 + 1.92 * k / n as f32) * hx;
                b.cuboid(
                    [x(i as f32 + 0.008), 0.02 * h, -hz + 0.1 * bt],
                    [x(i as f32 + 0.992), 0.98 * h, -hz + bt],
                );
            }
            b.part(&["rim"], METAL);
            let r = [[-1.0, 1.0], [-1.0, 0.0], [1.0, 0.0], [1.0, 1.0]];
            frame(b, &r, hx, h, (0.09 * hx).min(0.09 * h), -hz, -hz + 1.3 * bt);
        }
    }
    let rb = match shape {
        AssetShape::Heater => 0.2 * hx.min(0.5 * h),
        _ => 0.22 * hx.min(hy),
    };
    let z0 = -hz + 0.6 * bt;
    let l = hz - z0;
    b.part(&["boss"], METAL);
    let m = b.mark();
    if b.far {
        let f0 = b.face_mark();
        let dome = [
            [1.3, 0.0],
            [1.3, 0.38],
            [0.97, 0.44],
            [0.68, 0.84],
            [0.18, 1.0],
        ];
        b.lathe(
            &dome.map(|q| [q[0] * rb, z0 + q[1] * l]),
            (seg / 4).clamp(6, 8),
            false,
            0.0,
            0.0,
            1.0,
            1.0,
        );
        face_front(b, m, yc);
        // Lit as the round dome it stands for.
        b.lit_from(f0, [0.0, yc, hz - 1.2 * rb]);
        return Ok(());
    }
    b.lathe(
        &[
            // A flange, then a dome.
            [1.3 * rb, z0],
            [1.3 * rb, z0 + 0.32 * l],
            [1.22 * rb, z0 + 0.4 * l],
            [rb, z0 + 0.42 * l],
            [0.9 * rb, z0 + 0.66 * l],
            [0.62 * rb, z0 + 0.88 * l],
            [0.2 * rb, hz],
        ],
        seg,
        false,
        0.0,
        0.0,
        1.0,
        1.0,
    );
    face_front(b, m, yc);
    Ok(())
}
