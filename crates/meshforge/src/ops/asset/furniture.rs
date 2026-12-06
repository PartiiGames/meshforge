//! Chair and table.

use super::{
    err, size_of, AssetKind, AssetMaterial, AssetParams, Builder, TableShape, DEF_SEGMENTS,
};
use crate::ops::ShapeError;

pub(crate) const WOOD: AssetMaterial = AssetMaterial {
    name: "wood",
    color: [0.40, 0.22, 0.10, 1.0],
    metallic: 0.0,
    roughness: 0.75,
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
    b.part(&["seat"], WOOD);
    b.cuboid([-hx, sh - st, -hz], [hx, sh, hz]);
    b.part(&["legs"], WOOD);
    // Legs sit a little inside the seat's edges and reach into it, so no
    // two parts share a vertex or a coplanar face.
    let lx = hx - 0.6 * lt;
    let lz = hz - 0.6 * lt;
    for (x, z) in [(-lx, lz), (lx, lz), (-lx, -lz), (lx, -lz)] {
        let top = if back && z < 0.0 { h } else { sh - 0.5 * st };
        b.cuboid(
            [x - 0.5 * lt, 0.0, z - 0.5 * lt],
            [x + 0.5 * lt, top, z + 0.5 * lt],
        );
    }
    if back {
        let above = h - sh;
        let (y0, y1) = (sh + 0.35 * above, h - 0.04 * above);
        let t = 0.5 * lt;
        b.part(&["backrest"], WOOD);
        b.cuboid([-lx, y0, -lz - 0.5 * t], [lx, y1, -lz + 0.5 * t]);
        if arms {
            let ay = sh + (0.25 * above).min(0.25);
            let at = 0.8 * lt;
            b.part(&["arms"], WOOD);
            for x in [-lx, lx] {
                // Rest from the back post to the front, and its support.
                b.cuboid([x - 0.45 * lt, ay - at, -lz], [x + 0.45 * lt, ay, hz]);
                let fz = hz - 0.6 * lt;
                b.cuboid(
                    [x - 0.35 * lt, sh - 0.5 * st, fz - 0.35 * lt],
                    [x + 0.35 * lt, ay - 0.5 * at, fz + 0.35 * lt],
                );
            }
        }
    }
    Ok(())
}

/// Table: top, four legs, apron rails (rectangular tops). Tags: `tabletop`,
/// `legs`, `apron`.
pub(crate) fn table(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let [w, h, d] = size_of(AssetKind::Table, p);
    let shape = p.shape.unwrap_or_default();
    if shape == TableShape::Round && p.apron == Some(true) {
        return Err(err(
            "apron",
            "applies to rect tables only",
            "apron with shape rect",
            "drop \"apron\" for a round table",
        ));
    }
    let apron = shape == TableShape::Rect && p.apron.unwrap_or(true);
    let tt = (0.05 * h).min(0.04 * w.min(d)).max(1e-3);
    let lt = (0.06 * w.min(d)).min(0.1 * h).max(1e-3);
    let (hx, hz) = (0.5 * w, 0.5 * d);
    b.part(&["tabletop"], WOOD);
    let (lx, lz) = match shape {
        TableShape::Rect => {
            b.cuboid([-hx, h - tt, -hz], [hx, h, hz]);
            (hx - 1.5 * lt, hz - 1.5 * lt)
        }
        TableShape::Round => {
            let seg = p.segments.unwrap_or(DEF_SEGMENTS);
            b.lathe(&[[1.0, h - tt], [1.0, h]], seg, false, 0.0, 0.0, hx, hz);
            // Legs on the diagonals, well inside the rim.
            (0.45 * hx, 0.45 * hz)
        }
    };
    b.part(&["legs"], WOOD);
    for (x, z) in [(-lx, lz), (lx, lz), (-lx, -lz), (lx, -lz)] {
        b.cuboid(
            [x - 0.5 * lt, 0.0, z - 0.5 * lt],
            [x + 0.5 * lt, h - 0.5 * tt, z + 0.5 * lt],
        );
    }
    if apron {
        let ah = (0.12 * h).min(0.5 * (lx.min(lz) + 0.5 * lt)).max(1e-3);
        let at = 0.4 * lt;
        // Rails run into the legs and the top (no shared vertices).
        let (y0, y1) = (h - tt - ah, h - 0.5 * tt);
        b.part(&["apron"], WOOD);
        for z in [-lz, lz] {
            b.cuboid([-lx, y0, z - 0.5 * at], [lx, y1, z + 0.5 * at]);
        }
        for x in [-lx, lx] {
            b.cuboid([x - 0.5 * at, y0, -lz], [x + 0.5 * at, y1, lz]);
        }
    }
    Ok(())
}
