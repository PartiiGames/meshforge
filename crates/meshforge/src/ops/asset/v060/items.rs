//! Hand-held items: potion bottle, sword, axe, shield.

use super::containers::METAL;
use super::furniture::WOOD;
use super::{
    err, size_of, AssetKind, AssetMaterial, AssetParams, AssetShape, Builder, DEF_SEGMENTS,
};
use crate::ops::ShapeError;

const BOTTLE_GLASS: AssetMaterial = AssetMaterial {
    name: "bottle_glass",
    color: [0.75, 0.9, 0.95, 0.35],
    metallic: 0.0,
    roughness: 0.05,
    emissive: None,
};
const POTION: AssetMaterial = AssetMaterial {
    name: "potion",
    color: [0.6, 0.08, 0.7, 1.0],
    metallic: 0.0,
    roughness: 0.2,
    emissive: Some([0.25, 0.02, 0.3]),
};
const CORK: AssetMaterial = AssetMaterial {
    name: "cork",
    color: [0.55, 0.38, 0.22, 1.0],
    metallic: 0.0,
    roughness: 0.9,
    emissive: None,
};
const LEATHER: AssetMaterial = AssetMaterial {
    name: "leather",
    color: [0.25, 0.13, 0.07, 1.0],
    metallic: 0.0,
    roughness: 0.7,
    emissive: None,
};

/// Potion bottle: a round glass body with a neck and lip (`bottle_glass`
/// is see-through: alpha 0.35), the liquid inside it up to `fill` of the
/// body, and a cork reaching the top. Tags: `bottle`, `liquid`, `cork`.
pub(crate) fn potion_bottle(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let [w, h, d] = size_of(AssetKind::PotionBottle, p);
    let fill = p.fill.unwrap_or(0.7);
    if !(fill.is_finite() && (fill == 0.0 || (0.05..=1.0).contains(&fill))) {
        return Err(err(
            "fill",
            format!("must be 0 or 0.05..=1, got {fill}"),
            "number: 0 (empty) or 0.05 <= fill <= 1 (share of the body)",
            "0.7 (the default) is a full-looking potion",
        ));
    }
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
    b.part(&["bottle"], BOTTLE_GLASS);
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
        b.part(&["liquid"], POTION);
        b.lathe(&liq, seg, false, 0.0, 0.0, sx, sz);
    }
    b.part(&["cork"], CORK);
    b.lathe(
        &[
            [0.24, 0.76 * h],
            [0.26, 0.93 * h],
            [0.3, 0.97 * h],
            [0.27, h],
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
    let (g0, gh) = (0.25 * h, 0.03 * h);
    b.part(&["grip"], LEATHER);
    let gr = 0.7 * pr;
    b.lathe(
        &[[gr, 0.75 * ph], [gr, g0 + 0.5 * gh]],
        seg,
        false,
        0.0,
        0.0,
        1.0,
        1.0,
    );
    b.part(&["guard"], METAL);
    b.cuboid([-hx, g0, -hz], [hx, g0 + gh, hz]);
    // Blade: a diamond section (half width bw across x, half thickness bt
    // across z) from inside the guard, narrowing to 0.8 of it where the
    // point starts (one ratio for both, so every side is planar).
    let (bw, bt) = (0.12 * w, 0.15 * d);
    let y0 = g0 + 0.5 * gh;
    let tip = (2.5 * bw).min(0.2 * (h - y0));
    let y1 = h - tip;
    let ring = |y: f32, k: f32| {
        [
            [k * bw, y, 0.0],
            [0.0, y, k * bt],
            [-k * bw, y, 0.0],
            [0.0, y, -k * bt],
        ]
    };
    let mut pts: Vec<[f32; 3]> = ring(y0, 1.0).to_vec();
    pts.extend(ring(y1, 0.8));
    pts.push([0.0, h, 0.0]);
    let mut faces: Vec<Vec<u32>> = vec![vec![3, 2, 1, 0]];
    for i in 0..4u32 {
        let j = (i + 1) % 4;
        faces.push(vec![i, j, j + 4, i + 4]);
        faces.push(vec![i + 4, j + 4, 8]);
    }
    let refs: Vec<&[u32]> = faces.iter().map(|f| f.as_slice()).collect();
    b.part(&["blade"], METAL);
    b.solid(&pts, &refs);
    Ok(())
}

/// A blade-like solid along x through three cross-sections `(x, half
/// thickness in z, bottom y)`, flat on top at `top`.
fn head(b: &mut Builder, sec: [(f32, f32, f32); 3], top: f32) {
    let mut pts = Vec::with_capacity(12);
    for (x, t, yb) in sec {
        pts.extend([[x, top, -t], [x, top, t], [x, yb, t], [x, yb, -t]]);
    }
    b.solid(
        &pts,
        &[
            &[0, 4, 8, 9, 5, 1],
            &[3, 2, 6, 7],
            &[7, 6, 10, 11],
            &[1, 5, 6, 2],
            &[5, 9, 10, 6],
            &[0, 3, 7, 4],
            &[4, 7, 11, 8],
            &[0, 1, 2, 3],
            &[8, 11, 10, 9],
        ],
    );
}

/// Axe standing on its handle, head at the top: a single head (butt at
/// -X, edge at +X, the handle near the butt) or a `double` one (an edge on
/// each side, the handle in the middle). The head flares down towards its
/// edges and thins to them. Tags: `handle`, `head`.
pub(crate) fn axe(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let [w, h, d] = size_of(AssetKind::Axe, p);
    let double = p.double.unwrap_or(false);
    let (hx, hz) = (0.5 * w, 0.5 * d);
    let t = (0.12 * w).min(0.045 * h).min(0.9 * d);
    let hzh = (0.4 * t).min(0.4 * d);
    let he = (0.18 * h).min(0.9 * w);
    let hb = (0.32 * h).min(1.2 * w).max(he);
    let te = 0.12 * hz;
    let (xh, sec) = if double {
        (
            0.0,
            [(-hx, te, h - hb), (0.0, hz, h - he), (hx, te, h - hb)],
        )
    } else {
        (
            -hx + 0.8 * t,
            [
                (-hx, hz, h - he),
                (-hx + 1.6 * t, hz, h - he),
                (hx, te, h - hb),
            ],
        )
    };
    b.part(&["handle"], WOOD);
    b.cuboid([xh - 0.5 * t, 0.0, -hzh], [xh + 0.5 * t, h - 0.3 * he, hzh]);
    b.part(&["head"], METAL);
    head(b, sec, h);
    Ok(())
}

/// Shield standing on its lower edge, facing +Z: a `round` (oval when
/// width and height differ) board with a metal rim, a `heater` (flat top,
/// pointed bottom) or a `rect` board, each with a domed boss reaching the
/// front. Tags: `board`, `boss`, `rim` (round only).
pub(crate) fn shield(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let [w, h, d] = size_of(AssetKind::Shield, p);
    let shape = p.shape.unwrap_or(AssetShape::Round);
    if matches!(shape, AssetShape::Cone | AssetShape::Palm) {
        return Err(err(
            "shape",
            "cone is a tree's shape",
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
        b.map_from(mark, |q| [q[0], yc - q[2], q[1]]);
    };
    let yc = match shape {
        AssetShape::Heater => 0.6 * h,
        _ => hy,
    };
    b.part(&["board"], WOOD);
    match shape {
        AssetShape::Round => {
            let m = b.mark();
            b.lathe(
                &[[0.92, -hz + 0.1 * bt], [0.92, -hz + bt]],
                seg,
                false,
                0.0,
                0.0,
                hx,
                hy,
            );
            face_front(b, m, yc);
            b.part(&["rim"], METAL);
            let m = b.mark();
            let z1 = -hz + 1.3 * bt;
            b.lathe(
                &[[0.88, -hz], [1.0, -hz], [1.0, z1], [0.88, z1]],
                seg,
                true,
                0.0,
                0.0,
                hx,
                hy,
            );
            face_front(b, m, yc);
        }
        AssetShape::Heater => {
            let prof = [
                [-hx, h],
                [-hx, 0.6 * h],
                [-0.8 * hx, 0.33 * h],
                [-0.45 * hx, 0.13 * h],
                [0.0, 0.0],
                [0.45 * hx, 0.13 * h],
                [0.8 * hx, 0.33 * h],
                [hx, 0.6 * h],
                [hx, h],
            ];
            b.prism_z(&prof, None, -hz, -hz + bt);
        }
        AssetShape::Rect | AssetShape::Cone | AssetShape::Palm => b.cuboid([-hx, 0.0, -hz], [hx, h, -hz + bt]),
    }
    let rb = match shape {
        AssetShape::Heater => 0.2 * hx.min(0.5 * h),
        _ => 0.22 * hx.min(hy),
    };
    let z0 = -hz + 0.6 * bt;
    let l = hz - z0;
    b.part(&["boss"], METAL);
    let m = b.mark();
    b.lathe(
        &[
            [rb, z0],
            [rb, z0 + 0.3 * l],
            [0.75 * rb, z0 + 0.7 * l],
            [0.3 * rb, hz],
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
