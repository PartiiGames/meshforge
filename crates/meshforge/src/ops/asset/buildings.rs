//! House.

use super::build::dir;
use super::containers::{METAL, WOOD_DARK};
use super::furniture::WOOD;
use super::{err, AssetMaterial, AssetParams, Builder, RoofStyle};
use crate::ops::ShapeError;

const WALL: AssetMaterial = AssetMaterial {
    name: "wall",
    color: [0.80, 0.74, 0.60, 1.0],
    metallic: 0.0,
    roughness: 0.9,
    emissive: None,
};
pub(crate) const ROOF: AssetMaterial = AssetMaterial {
    name: "roof",
    color: [0.45, 0.12, 0.08, 1.0],
    metallic: 0.0,
    roughness: 0.8,
    emissive: None,
};
const GLASS: AssetMaterial = AssetMaterial {
    name: "glass",
    color: [0.45, 0.62, 0.78, 1.0],
    metallic: 0.0,
    roughness: 0.1,
    emissive: None,
};
const BRICK: AssetMaterial = AssetMaterial {
    name: "brick",
    color: [0.36, 0.17, 0.12, 1.0],
    metallic: 0.0,
    roughness: 0.95,
    emissive: None,
};
pub(crate) const STONE: AssetMaterial = AssetMaterial {
    name: "stone",
    color: [0.36, 0.34, 0.33, 1.0],
    metallic: 0.0,
    roughness: 0.95,
    emissive: None,
};

/// Storey height when the size leaves the height open.
const FLOOR_H: f32 = 2.7;
/// Roof slope (rise over half the depth) of gable and hip roofs.
const SLOPE: f32 = 0.7;

/// Window centres along x in `[a, b]`: `k` evenly spaced.
fn spread(a: f32, b: f32, k: u32) -> Vec<f32> {
    (0..k)
        .map(|i| a + (b - a) * (i as f32 + 0.5) / k as f32)
        .collect()
}

/// House: walls (with gable ends for a gable roof), roof, front door,
/// windows on the front and back of every floor, chimney. Tags: `walls`,
/// `roof`, `door`, `windows`, `chimney`.
pub(crate) fn house(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let floors = p.floors.unwrap_or(1);
    if !(1..=4).contains(&floors) {
        return Err(err(
            "floors",
            format!("must be 1..=4, got {floors}"),
            "int, 1 <= floors <= 4",
            "1 for a cottage, 2 for a town house",
        ));
    }
    let windows = p.windows.unwrap_or(2);
    // Far away a house with many windows does without the smaller trim.
    let plain = p.far && windows * floors > 8;
    if windows > 8 {
        return Err(err(
            "windows",
            format!("must be 0..=8, got {windows}"),
            "int, 0 <= windows <= 8 (per floor, front and back)",
            "2 is typical",
        ));
    }
    let roof = p.roof.unwrap_or_default();
    let door = p.door.unwrap_or(true);
    let chimney = p.chimney.unwrap_or(true);
    let size = p.size.unwrap_or([6.0, f32::NAN, 5.0]);
    let (w, d) = (size[0], size[2]);
    let o = (0.05 * w.min(d)).min(0.3);
    let (ww, wd) = (w - 2.0 * o, d - 2.0 * o);
    let natural_roof = match roof {
        RoofStyle::Gable | RoofStyle::Hip => 0.5 * d * SLOPE,
        RoofStyle::Flat => (0.04 * w.min(d)).min(0.3),
    };
    let chim_extra = if chimney {
        match roof {
            RoofStyle::Flat => (0.12 * w.min(d)).min(0.9),
            _ => (0.08 * w.min(d)).min(0.5),
        }
    } else {
        0.0
    };
    // A given height caps the chimney's rise at a fifth of it, so a low,
    // wide house keeps its walls above the ground.
    let chim_extra = if size[1].is_nan() {
        chim_extra
    } else {
        chim_extra.min(0.2 * size[1])
    };
    let (eave, ridge, top) = if size[1].is_nan() {
        let eave = floors as f32 * FLOOR_H;
        (eave, eave + natural_roof, eave + natural_roof + chim_extra)
    } else {
        let top = size[1];
        let ridge = top - chim_extra;
        let rh = match roof {
            RoofStyle::Flat => natural_roof.min(0.1 * ridge),
            _ => natural_roof.clamp(0.15 * ridge, 0.5 * ridge),
        };
        (ridge - rh, ridge, top)
    };
    let fh = eave / floors as f32;
    let (hx, hz) = (0.5 * ww, 0.5 * wd);
    let rh = ridge - eave;
    // Roof slab thickness: proportional, at most 0.25 m and half the roof
    // height (max then min: never a clamp with crossed bounds).
    let rt = (0.12 * rh).max(0.02 * w.min(d)).min(0.25).min(0.5 * rh);

    // Trim stands this far out of the walls.
    let dp = (0.01 * w.min(d)).min(0.05);
    // A gable roof carries a ridge cap; its slabs end just under it.
    let rc = if roof == RoofStyle::Gable {
        0.35 * rt
    } else {
        0.0
    };
    let (ridge_top, ridge) = (ridge, ridge - rc);
    let rh = rh - rc;

    // Walls; a gable roof gets gable ends reaching into the roof slab.
    b.part(&["walls"], WALL);
    let s = rh / (0.5 * d);
    let gable = |z: f32| ridge - s * z.abs() - 0.5 * rt;
    // How high a post at the corners may go (inside the roof).
    let wall_top = match roof {
        RoofStyle::Gable => gable(hz),
        RoofStyle::Hip => eave - 0.5 * rt,
        RoofStyle::Flat => eave + 0.5 * rh,
    };
    match roof {
        RoofStyle::Gable => {
            let prof = [
                [-hz, 0.0],
                [hz, 0.0],
                [hz, gable(hz)],
                [0.0, gable(0.0)],
                [-hz, gable(hz)],
            ];
            b.prism_x(&prof, None, -hx, hx);
        }
        _ => {
            let bevel = std::mem::take(&mut b.bevel);
            b.cuboid([-hx, 0.0, -hz], [hx, wall_top, hz]);
            b.bevel = bevel;
        }
    }
    // A stone footing, and a timber frame: corner posts, a beam at every
    // floor and under the eaves.
    let foot = 0.09 * fh;
    b.part(&["walls"], STONE);
    b.cuboid(
        [-hx - 0.6 * dp, 0.0, -hz - 0.6 * dp],
        [hx + 0.6 * dp, foot, hz + 0.6 * dp],
    );
    b.part(&["walls"], WOOD_DARK);
    let tw = (0.035 * ww.min(wd)).min(0.07 * fh);
    let pr = 0.45 * dp;
    for (sx, sz) in [(-1.0f32, -1.0f32), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
        let (x0, x1) = (sx * (hx + pr), sx * (hx - tw));
        let (z0, z1) = (sz * (hz + pr), sz * (hz - tw));
        b.cuboid(
            [x0.min(x1), 0.9 * foot, z0.min(z1)],
            [x0.max(x1), wall_top - 0.02 * tw, z0.max(z1)],
        );
    }
    // Beams run into the posts, a hair further in.
    let q = 0.85 * pr;
    for i in 1..=floors {
        let y1 = if i == floors {
            // Just below the roof's underside.
            eave - rt - 0.1 * tw
        } else {
            i as f32 * fh + 0.5 * tw
        };
        let y0 = y1 - tw;
        for s in [-1.0f32, 1.0] {
            let (a, c) = (s * (hz + q), s * (hz - tw));
            b.cuboid(
                [-hx + 0.5 * tw, y0, a.min(c)],
                [hx - 0.5 * tw, y1, a.max(c)],
            );
            let (a, c) = (s * (hx + q), s * (hx - tw));
            b.cuboid(
                [a.min(c), y0 + 0.03 * tw, -hz + 0.5 * tw],
                [a.max(c), y1 + 0.03 * tw, hz - 0.5 * tw],
            );
        }
    }
    if roof == RoofStyle::Gable && !plain {
        // A king post in each gable.
        for s in [-1.0f32, 1.0] {
            let (a, c) = (s * (hx + 0.7 * pr), s * (hx - tw));
            b.cuboid(
                [a.min(c), eave - rt - 0.5 * tw, -0.5 * tw],
                [a.max(c), gable(0.5 * tw), 0.5 * tw],
            );
        }
    }

    b.part(&["roof"], ROOF);
    let (rx, rz) = (0.5 * w, 0.5 * d);
    let roof_from = b.face_mark();
    match roof {
        RoofStyle::Gable => {
            // An inverted-V slab: top at the eaves = eave, ridge = ridge.
            let prof = [
                [rz, eave - rt],
                [rz, eave],
                [0.0, ridge],
                [-rz, eave],
                [-rz, eave - rt],
                [0.0, ridge - rt],
            ];
            b.prism_x(&prof, Some(&[&[0, 1, 2, 5], &[2, 3, 4, 5]]), -rx, rx);
            b.slope_uvs_since(roof_from);
            // A cap over the ridge, and boards under the slabs' ends.
            let cw = (1.6 * rt).min(0.4 * rz);
            let y = |z: f32| ridge - s * z;
            b.prism_x(
                &[
                    [cw, y(cw) - 0.2 * rt],
                    [cw, y(cw) + 0.8 * rc],
                    [0.25 * cw, ridge_top],
                    [-0.25 * cw, ridge_top],
                    [-cw, y(cw) + 0.8 * rc],
                    [-cw, y(cw) - 0.2 * rt],
                ],
                None,
                -0.998 * rx,
                0.998 * rx,
            );
            b.part(&["roof"], WOOD_DARK);
            let bt = (0.35 * (rx - hx)).max(0.2 * dp);
            for sx in [-1.0f32, 1.0] {
                if plain {
                    break;
                }
                let x = sx * (0.997 * rx - 0.5 * bt);
                for sz in [-1.0f32, 1.0] {
                    // Along the slope, its upper half sunk in the slab; the
                    // two overlap at the ridge.
                    let k = if sz < 0.0 { 0.994 } else { 1.0 };
                    let a = [x, eave - rt, sz * 0.975 * rz];
                    let c = [x, ridge - rt - 0.02 * rt * k, sz * 0.004 * rz];
                    let ax = dir(a, c);
                    let up = [0.0, ax[2].abs(), -ax[1] * ax[2].signum()];
                    let side = super::build::cross(ax, up);
                    let len =
                        ((c[1] - a[1]) * (c[1] - a[1]) + (c[2] - a[2]) * (c[2] - a[2])).sqrt();
                    let mid = [0, 1, 2].map(|i| 0.5 * (a[i] + c[i]));
                    b.obox(
                        mid,
                        [ax, up, side],
                        [0.5 * len, 0.45 * rt * k, 0.5 * bt * k],
                    );
                }
            }
        }
        RoofStyle::Hip => {
            let yb = eave - rt;
            let base = [
                [-rx, yb, -rz],
                [rx, yb, -rz],
                [rx, yb, rz],
                [-rx, yb, rz],
                [-rx, eave, -rz],
                [rx, eave, -rz],
                [rx, eave, rz],
                [-rx, eave, rz],
            ];
            let mut pts: Vec<[f32; 3]> = base.to_vec();
            let half = (rx - rz).abs();
            let eaves: [&[u32]; 5] = [
                &[0, 1, 2, 3],
                &[0, 4, 5, 1],
                &[1, 5, 6, 2],
                &[2, 6, 7, 3],
                &[3, 7, 4, 0],
            ];
            let mut faces: Vec<Vec<u32>> = eaves.iter().map(|f| f.to_vec()).collect();
            if half < 1e-4 * rx.max(rz) {
                pts.push([0.0, ridge, 0.0]);
                for (a, c) in [(5, 4), (6, 5), (7, 6), (4, 7)] {
                    faces.push(vec![a, c, 8]);
                }
            } else if rx > rz {
                pts.push([-half, ridge, 0.0]);
                pts.push([half, ridge, 0.0]);
                faces.push(vec![5, 4, 8, 9]);
                faces.push(vec![6, 5, 9]);
                faces.push(vec![7, 6, 9, 8]);
                faces.push(vec![4, 7, 8]);
            } else {
                pts.push([0.0, ridge, -half]);
                pts.push([0.0, ridge, half]);
                faces.push(vec![5, 4, 8]);
                faces.push(vec![6, 5, 8, 9]);
                faces.push(vec![7, 6, 9]);
                faces.push(vec![4, 7, 9, 8]);
            }
            let refs: Vec<&[u32]> = faces.iter().map(|f| f.as_slice()).collect();
            b.solid(&pts, &refs);
            b.slope_uvs_since(roof_from);
        }
        RoofStyle::Flat => b.cuboid([-rx, eave, -rz], [rx, ridge, rz]),
    }

    // Door and windows stand a little proud of the walls.
    let dh = (0.75 * fh).min(2.1);
    let dw = (0.45 * dh).min(0.25 * ww);
    // The room between the walls and the edge of the size.
    let out = o;
    if door && b.far {
        let (w, l) = (0.57 * dw, 0.44 * dw);
        b.framed(
            [-w, w, 0.0, 1.03 * dh],
            [-l, l, 0.0, 0.965 * dh],
            [hz - 0.1 * dp, hz + 1.4 * dp],
            &["door"],
            [WOOD_DARK, WOOD],
        );
    } else if door {
        b.part(&["door"], WOOD);
        let n = 4;
        let (l, y0) = (0.44 * dw, 0.02 * dh);
        for i in 0..n {
            let x = |k: f32| -l + 2.0 * l * k / n as f32;
            b.cuboid(
                [x(i as f32 + 0.006), y0, hz - dp],
                [x(i as f32 + 0.994), 0.965 * dh, hz + 0.7 * dp],
            );
        }
        b.part(&["door"], WOOD_DARK);
        // Frame: two posts and a lintel over them.
        let fw = 0.07 * dw;
        for s in [-1.0f32, 1.0] {
            let (a, c) = (s * (0.5 * dw + fw), s * 0.43 * dw);
            b.cuboid(
                [a.min(c), 0.0, hz - dp],
                [a.max(c), 0.97 * dh, hz + 1.3 * dp],
            );
        }
        b.cuboid(
            [-0.5 * dw - 2.0 * fw, 0.96 * dh, hz - dp],
            [0.5 * dw + 2.0 * fw, dh + fw, hz + 1.5 * dp],
        );
        // Two iron straps and a knob, a stone step in front.
        b.part(&["door"], METAL);
        for y in [0.2, 0.76] {
            b.cuboid(
                [-0.425 * dw, y * dh, hz],
                [0.3 * dw, (y + 0.035) * dh, hz + 0.85 * dp],
            );
        }
        let k = 0.028 * dh;
        b.cuboid(
            [0.33 * dw - k, 0.46 * dh, hz],
            [
                0.33 * dw + 0.4 * k,
                0.46 * dh + 1.6 * k,
                hz + (1.8 * dp).min(0.9 * out),
            ],
        );
    }
    if door {
        b.part(&["door"], STONE);
        b.cuboid(
            [-0.75 * dw, 0.0, hz - dp],
            [0.75 * dw, 0.4 * foot, hz + (0.35 * dw).min(0.92 * out)],
        );
    }
    if windows > 0 {
        b.part(&["windows"], GLASS);
        let win_h = 0.38 * fh;
        let sill = 0.35 * fh;
        let (nl, nr) = (windows.div_ceil(2), windows / 2);
        let gap = 0.5 * dw + 0.15 * fh;
        // Room per window: the narrowest layout decides every width.
        let mut room = ww / windows as f32;
        if door {
            room = room.min((hx - gap) / nl as f32);
        }
        let mut win_w = (0.32 * fh).min(1.2);
        if win_w > 0.75 * room {
            let nw = 0.75 * room;
            if nw.is_nan() || nw < 0.08 * fh {
                return Err(err(
                    "windows",
                    format!("{windows} windows per floor do not fit a {ww:.2} m wall"),
                    "fewer windows, or a wider house",
                    "lower \"windows\" or raise size's x",
                ));
            }
            b.warnings.push(format!(
                "asset: windows narrowed to {nw:.2} m to fit {windows} per floor"
            ));
            win_w = nw;
        }
        let hw = 0.5 * win_w;
        // The more windows, the smaller each is on the house, and the
        // plainer.
        let detail = match windows * floors {
            0..=4 if room > 3.4 * hw => Window::Shutters,
            0..=6 => Window::Plain,
            7..=16 => Window::Sharp,
            _ => Window::Simple,
        };
        for floor in 0..floors {
            let y0 = floor as f32 * fh + sill;
            for front in [true, false] {
                let z = if front { hz } else { -hz };
                let xs: Vec<f32> = if door && front && floor == 0 {
                    let mut v = spread(-hx, -gap, nl);
                    v.extend(spread(gap, hx, nr));
                    v
                } else {
                    spread(-hx, hx, windows)
                };
                let s = if front { 1.0 } else { -1.0 };
                for x in xs {
                    window(b, [x, y0, z], s, [hw, win_h], dp, detail);
                }
            }
        }
    }

    if chimney {
        let cw = (0.1 * w.min(d)).min(0.7);
        let (cx, cz) = (0.25 * ww, -0.2 * wd);
        let y0 = match roof {
            RoofStyle::Flat => eave,
            _ => eave - rt,
        };
        let brick = if b.textured { BRICK } else { STONE };
        b.part(&["chimney"], brick);
        let bevel = std::mem::take(&mut b.bevel);
        let neck = top - 0.32 * chim_extra;
        b.cuboid(
            [cx - 0.42 * cw, y0, cz - 0.42 * cw],
            [cx + 0.42 * cw, top - 0.2 * chim_extra, cz + 0.42 * cw],
        );
        b.bevel = bevel;
        b.part(&["chimney"], STONE);
        b.cuboid(
            [cx - 0.5 * cw, neck, cz - 0.5 * cw],
            [cx + 0.5 * cw, top - 0.12 * chim_extra, cz + 0.5 * cw],
        );
        // The flue, dark inside.
        let f0 = b.face_mark();
        b.cuboid(
            [cx - 0.26 * cw, neck, cz - 0.26 * cw],
            [cx + 0.26 * cw, top, cz + 0.26 * cw],
        );
        b.tone_since(f0, 0.3);
    }
    Ok(())
}

/// How much of a window is modelled.
#[derive(Clone, Copy, PartialEq)]
enum Window {
    /// A chamfered frame, glazing bars, a deep sill and open shutters.
    Shutters,
    /// The same without the shutters.
    Plain,
    /// Its boards' edges sharp.
    Sharp,
    /// Glass on a board, one bar and a sill.
    Simple,
}

/// A window on a wall facing `s` along z. `at` is the middle of its
/// lower edge on the wall, `[hw, wh]` its half width and height.
fn window(b: &mut Builder, at: [f32; 3], s: f32, [hw, wh]: [f32; 2], dp: f32, detail: Window) {
    let full = detail == Window::Shutters;
    let [x, y, z] = at;
    let slab = |b: &mut Builder, x0: f32, x1: f32, y0: f32, y1: f32, out: f32| {
        let (a, c) = (z - s * dp, z + s * out * dp);
        b.cuboid([x0, y0, a.min(c)], [x1, y1, a.max(c)]);
    };
    let t = 0.13 * hw;
    if b.far {
        let (e, i) = (hw + 0.5 * t, hw - 0.6 * t);
        b.framed(
            [x - e, x + e, y - 0.7 * t, y + wh + 0.7 * t],
            [x - i, x + i, y + 0.6 * t, y + wh - 0.6 * t],
            [z - 0.1 * s * dp, z + s * dp],
            &["windows"],
            [WOOD_DARK, GLASS],
        );
        if matches!(detail, Window::Shutters | Window::Plain) {
            b.part(&["windows"], WOOD_DARK);
            let m = 0.4 * t;
            slab(b, x - m, x + m, y + 0.02 * wh, y + 0.98 * wh, 1.15);
            let c = y + 0.55 * wh;
            slab(b, x - 0.96 * hw, x + 0.96 * hw, c - m, c + m, 1.1);
        }
        if full {
            b.part(&["windows"], WOOD);
            b.mixed = true;
            for q in [-1.0f32, 1.0] {
                let (a, c) = (x + q * (hw + 0.6 * t), x + q * (1.62 * hw + 0.6 * t));
                slab(b, a.min(c), a.max(c), y + 0.02 * wh, y + 0.98 * wh, 0.6);
            }
        }
        return;
    }
    let bevel = std::mem::take(&mut b.bevel);
    if detail == Window::Simple {
        b.part(&["windows"], WOOD_DARK);
        let (e, m) = (hw + 0.4 * t, 0.5 * t);
        slab(b, x - e, x + e, y, y + wh + 0.8 * t, 0.45);
        slab(b, x - m, x + m, y + 0.02 * wh, y + 0.98 * wh, 0.95);
        slab(b, x - hw - t, x + hw + t, y - 0.8 * t, y + 0.5 * t, 1.3);
        b.part(&["windows"], GLASS);
        let g = hw - 0.6 * t;
        slab(b, x - g, x + g, y + 0.06 * wh, y + wh - 0.6 * t, 0.7);
        b.bevel = bevel;
        return;
    }
    b.part(&["windows"], GLASS);
    slab(
        b,
        x - 0.95 * hw,
        x + 0.95 * hw,
        y + 0.03 * wh,
        y + 0.97 * wh,
        0.25,
    );
    b.part(&["windows"], WOOD_DARK);
    let m = 0.4 * t;
    slab(b, x - m, x + m, y + 0.02 * wh, y + 0.98 * wh, 0.7);
    slab(
        b,
        x - 0.96 * hw,
        x + 0.96 * hw,
        y + 0.55 * wh - m,
        y + 0.55 * wh + m,
        0.65,
    );
    if detail != Window::Sharp {
        b.bevel = bevel;
    }
    for q in [-1.0f32, 1.0] {
        let (a, c) = (x + q * (hw + 0.4 * t), x + q * (hw - 0.6 * t));
        slab(b, a.min(c), a.max(c), y + 0.01 * wh, y + 0.99 * wh, 1.1);
    }
    slab(
        b,
        x - hw - t,
        x + hw + t,
        y + wh - 0.6 * t,
        y + wh + 0.8 * t,
        1.3,
    );
    slab(
        b,
        x - hw - t,
        x + hw + t,
        y - 0.8 * t,
        y + 0.5 * t,
        if full { 2.0 } else { 1.3 },
    );
    b.bevel = 0.0;
    if full {
        // Shutters, folded back against the wall.
        b.part(&["windows"], WOOD);
        for q in [-1.0f32, 1.0] {
            for i in 0..2 {
                let e = |k: f32| x + q * (hw + 0.6 * t + 0.62 * hw * k);
                let (a, c) = (e(0.5 * i as f32 + 0.01), e(0.5 * i as f32 + 0.49));
                slab(b, a.min(c), a.max(c), y + 0.02 * wh, y + 0.98 * wh, 0.6);
            }
            for v in [0.18, 0.74] {
                let (a, c) = (x + q * (hw + 0.75 * t), x + q * (hw + 0.55 * t + 0.6 * hw));
                slab(b, a.min(c), a.max(c), y + v * wh, y + (v + 0.09) * wh, 0.9);
            }
        }
    }
    b.bevel = bevel;
}
