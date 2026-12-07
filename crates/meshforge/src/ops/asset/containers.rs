//! Barrel and crate.

use super::build::dir;
use super::furniture::WOOD;
use super::{err, size_of, AssetKind, AssetMaterial, AssetParams, Builder, DEF_SEGMENTS};
use crate::ops::ShapeError;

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

/// Barrel: a bulging body (top cap tagged `lid` too) and metal hoops.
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
    // Unit radius space: the body's middle radius is 1, scaled at the end
    // so the widest part (a hoop or the body) is half the size.
    let r_end = 1.0 / (1.0 + bulge);
    let radius = |t: f32| {
        let u = 2.0 * t - 1.0;
        r_end + (1.0 - r_end) * (1.0 - u * u)
    };
    let ht = 0.035; // hoop thickness, unit radius
    let hw = 0.05 * h; // hoop height
    let fr: Vec<f32> = hoop_heights(hoops);
    let mut rings: Vec<[[f32; 2]; 4]> = Vec::new();
    let mut widest = 1.0f32;
    for &f in &fr {
        let (y0, y1) = ((f * h - 0.5 * hw).max(0.0), (f * h + 0.5 * hw).min(h));
        let (ra, rb) = (radius(y0 / h), radius(y1 / h));
        let (ri, ro) = (ra.min(rb) - ht, ra.max(rb) + ht);
        widest = widest.max(ro);
        rings.push([[ri, y0], [ro, y0], [ro, y1], [ri, y1]]);
    }
    let k = 1.0 / widest;
    let (sx, sz) = (0.5 * w * k, 0.5 * d * k);
    let n = 10;
    let profile: Vec<[f32; 2]> = (0..=n)
        .map(|i| {
            let t = i as f32 / n as f32;
            [radius(t), t * h]
        })
        .collect();
    b.part(&["body"], WOOD);
    if let Some(top) = b.lathe(&profile, seg, false, 0.0, 0.0, sx, sz) {
        b.tag_face(top, "lid");
    }
    if !rings.is_empty() {
        b.part(&["hoops"], METAL);
        for r in &rings {
            b.lathe(r, seg, true, 0.0, 0.0, sx, sz);
        }
    }
    Ok(())
}

/// Crate: a core box, 12 edge beams standing proud of it, and a diagonal
/// brace on each side. Tags: `body`, `frame`, `braces`.
pub(crate) fn crate_box(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let [w, h, d] = size_of(AssetKind::Crate, p);
    let braces = p.braces.unwrap_or(true);
    let fb = 0.12 * w.min(h).min(d);
    let ft = 0.35 * fb;
    let (hx, hz) = (0.5 * w, 0.5 * d);
    b.part(&["body"], WOOD);
    b.cuboid([-hx + ft, ft, -hz + ft], [hx - ft, h - ft, hz - ft]);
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
        let (ya, yb) = (fb, h - fb);
        // Front and back (in the XY plane), then left and right (ZY); each
        // sinks into the core and stays inside the frame's outer faces.
        let (off, half) = (0.75 * ft, 0.45 * ft);
        for z in [hz - off, -hz + off] {
            let (a, c) = ([-hx + fb, ya, z], [hx - fb, yb, z]);
            brace(b, a, c, [0.0, 0.0, 1.0], bw, half, fb);
        }
        for x in [hx - off, -hx + off] {
            let (a, c) = ([x, ya, hz - fb], [x, yb, -hz + fb]);
            brace(b, a, c, [1.0, 0.0, 0.0], bw, half, fb);
        }
    }
    Ok(())
}

/// A board from `a` to `c` (shortened by `inset` at both ends), lying in
/// the plane with normal `n`: half width `hw`, half thickness `ht`.
fn brace(b: &mut Builder, a: [f32; 3], c: [f32; 3], n: [f32; 3], hw: f32, ht: f32, inset: f32) {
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
    let half = (0.5 * len - 0.5 * inset).max(hw);
    b.obox(mid, [ax, side, n], [half, hw, ht]);
}
