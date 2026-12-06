//! House.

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
const ROOF: AssetMaterial = AssetMaterial {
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

    // Walls; a gable roof gets gable ends reaching into the roof slab.
    b.part(&["walls"], WALL);
    match roof {
        RoofStyle::Gable => {
            let s = rh / (0.5 * d);
            let gable = |z: f32| ridge - s * z.abs() - 0.5 * rt;
            let prof = [
                [-hz, 0.0],
                [hz, 0.0],
                [hz, gable(hz)],
                [0.0, gable(0.0)],
                [-hz, gable(hz)],
            ];
            b.prism_x(&prof, None, -hx, hx);
        }
        RoofStyle::Hip => b.cuboid([-hx, 0.0, -hz], [hx, eave - 0.5 * rt, hz]),
        RoofStyle::Flat => b.cuboid([-hx, 0.0, -hz], [hx, eave + 0.5 * rh, hz]),
    }

    b.part(&["roof"], ROOF);
    let (rx, rz) = (0.5 * w, 0.5 * d);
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
        }
        RoofStyle::Flat => b.cuboid([-rx, eave, -rz], [rx, ridge, rz]),
    }

    // Door and windows stand a little proud of the walls.
    let dp = (0.01 * w.min(d)).min(0.05);
    let dh = (0.75 * fh).min(2.1);
    let dw = (0.45 * dh).min(0.25 * ww);
    if door {
        b.part(&["door"], WOOD);
        b.cuboid([-0.5 * dw, 0.0, hz - dp], [0.5 * dw, dh, hz + dp]);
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
                for x in xs {
                    b.cuboid([x - hw, y0, z - dp], [x + hw, y0 + win_h, z + dp]);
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
        b.part(&["chimney"], STONE);
        b.cuboid(
            [cx - 0.5 * cw, y0, cz - 0.5 * cw],
            [cx + 0.5 * cw, top, cz + 0.5 * cw],
        );
    }
    Ok(())
}
