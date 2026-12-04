//! Synthetic garments fitted to a body (design §21.5): the product test for
//! garments made by a generator, with no garment tags. Each garment is
//! built from rings fitted to the body's own vertices (a ring's extent
//! measured at its height or along an arm, plus a margin), so it sits on
//! any body, and from a fixed table of unit-circle points: only `+ - * /`
//! and `sqrt` are used, so the meshes are identical on every target (the
//! determinism cases hash transfers onto them, native and wasm32).
//!
//! Shared by `tests/garment_synth.rs`, `tests/determinism.rs` and
//! `bench-weights` (`--det-hash`).
#![allow(dead_code)]

use meshforge::{Point3, Skeleton};

/// The 16 points of the unit circle at 22.5° steps (x = cos, z = sin).
const CIRCLE: [[f32; 2]; 16] = [
    [1.0, 0.0],
    [0.923_879_5, 0.382_683_43],
    [0.707_106_77, 0.707_106_77],
    [0.382_683_43, 0.923_879_5],
    [0.0, 1.0],
    [-0.382_683_43, 0.923_879_5],
    [-0.707_106_77, 0.707_106_77],
    [-0.923_879_5, 0.382_683_43],
    [-1.0, 0.0],
    [-0.923_879_5, -0.382_683_43],
    [-0.707_106_77, -0.707_106_77],
    [-0.382_683_43, -0.923_879_5],
    [0.0, -1.0],
    [0.382_683_43, -0.923_879_5],
    [0.707_106_77, -0.707_106_77],
    [0.923_879_5, -0.382_683_43],
];

/// A garment: its name, mesh, and whether it has a neck opening (the
/// collar rule should find one).
pub struct Garment {
    pub name: &'static str,
    pub positions: Vec<Point3>,
    pub tris: Vec<[u32; 3]>,
    pub neck_opening: bool,
}

fn joint(s: &Skeleton, base: &str) -> Point3 {
    let j = s
        .bones
        .iter()
        .position(|b| b.name.rsplit(':').next() == Some(base))
        .unwrap_or_else(|| panic!("no joint {base}"));
    let m = &s.bones[j].bind;
    [m[12], m[13], m[14]]
}

/// An elliptic ring round the body at height `y`: the extent of the body's
/// vertices within 1.5 cm of `y` and `|x - cx| < xmax`, plus `margin`.
/// `None` when no vertex is there.
fn trunk_ring(body: &[Point3], y: f32, cx: f32, xmax: f32, margin: f32) -> Option<(f32, f32, f32, f32)> {
    let (mut rx, mut zmin, mut zmax) = (0.0f32, f32::MAX, f32::MIN);
    let mut any = false;
    for p in body {
        if (p[1] - y).abs() < 0.015 && (p[0] - cx).abs() < xmax {
            rx = rx.max((p[0] - cx).abs());
            zmin = zmin.min(p[2]);
            zmax = zmax.max(p[2]);
            any = true;
        }
    }
    any.then_some((cx, (zmin + zmax) * 0.5, rx + margin, (zmax - zmin) * 0.5 + margin))
}

/// Rings of points (`rings[i]` has 16 points, or a contiguous subset for a
/// sheet) joined into quads, two triangles each. `closed` joins each ring's
/// last point to its first.
fn loft(rings: &[Vec<Point3>], closed: bool) -> (Vec<Point3>, Vec<[u32; 3]>) {
    let n = rings[0].len();
    let mut pos = Vec::new();
    for r in rings {
        pos.extend_from_slice(r);
    }
    let mut tris = Vec::new();
    let segs = if closed { n } else { n - 1 };
    for i in 0..rings.len() - 1 {
        for s in 0..segs {
            let a = (i * n + s) as u32;
            let b = (i * n + (s + 1) % n) as u32;
            let c = a + n as u32;
            let d = b + n as u32;
            tris.push([a, c, d]);
            tris.push([a, d, b]);
        }
    }
    (pos, tris)
}

fn ellipse(cx: f32, y: f32, cz: f32, rx: f32, rz: f32, pick: &[usize]) -> Vec<Point3> {
    pick.iter().map(|&i| [cx + rx * CIRCLE[i][0], y, cz + rz * CIRCLE[i][1]]).collect()
}

fn merge(parts: Vec<(Vec<Point3>, Vec<[u32; 3]>)>) -> (Vec<Point3>, Vec<[u32; 3]>) {
    let (mut pos, mut tris) = (Vec::new(), Vec::new());
    for (p, t) in parts {
        let off = pos.len() as u32;
        pos.extend(p);
        tris.extend(t.into_iter().map(|t| t.map(|v| v + off)));
    }
    (pos, tris)
}

fn sub3(a: Point3, b: Point3) -> Point3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn unit(v: Point3) -> Point3 {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    [v[0] / l, v[1] / l, v[2] / l]
}

fn cross3(a: Point3, b: Point3) -> Point3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// A sleeve: a tube along the segment `a` → `b` from `t0` to `t1`, its
/// radius the body's extent round the segment there plus `margin`.
fn sleeve(body: &[Point3], a: Point3, b: Point3, t0: f32, t1: f32, rings: usize, margin: f32) -> (Vec<Point3>, Vec<[u32; 3]>) {
    let d = sub3(b, a);
    let len2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
    let ax = unit(d);
    let u = unit(cross3(ax, [0.0, 0.0, 1.0]));
    let v = cross3(ax, u);
    let mut r = 0.0f32;
    for p in body {
        let q = sub3(*p, a);
        let t = (q[0] * d[0] + q[1] * d[1] + q[2] * d[2]) / len2;
        if t < t0 || t > t1 {
            continue;
        }
        let c = [a[0] + t * d[0], a[1] + t * d[1], a[2] + t * d[2]];
        let e = sub3(*p, c);
        let dist = (e[0] * e[0] + e[1] * e[1] + e[2] * e[2]).sqrt();
        if dist < 0.07 {
            r = r.max(dist);
        }
    }
    let r = r + margin;
    let rs: Vec<Vec<Point3>> = (0..=rings)
        .map(|i| {
            let t = t0 + (t1 - t0) * i as f32 / rings as f32;
            let c = [a[0] + t * d[0], a[1] + t * d[1], a[2] + t * d[2]];
            CIRCLE.iter().map(|k| [c[0] + r * (k[0] * u[0] + k[1] * v[0]), c[1] + r * (k[0] * u[1] + k[1] * v[1]), c[2] + r * (k[0] * u[2] + k[1] * v[2])]).collect()
        })
        .collect();
    loft(&rs, true)
}

/// The torso tube from `y0` up to `y1` (`rings` steps), its rings fitted to
/// the trunk (within 0.75 of the half span from the midline).
fn torso(body: &[Point3], s: &Skeleton, y0: f32, y1: f32, rings: usize, pick: &[usize]) -> Vec<Vec<Point3>> {
    let nk = joint(s, "Neck");
    let half = (joint(s, "LeftArm")[0] - nk[0]).abs();
    let mut out = Vec::new();
    let mut last = None;
    for i in 0..=rings {
        let y = y0 + (y1 - y0) * i as f32 / rings as f32;
        let r = trunk_ring(body, y, nk[0], 0.75 * half, 0.015).or(last).expect("a torso ring");
        last = Some(r);
        out.push(ellipse(r.0, y, r.1, r.2, r.3, pick));
    }
    out
}

/// The four synthetic garments on `body` (positions) with skeleton `s`:
/// a tee (torso open at the neck and hem, two sleeves), a skirt (no neck
/// opening), a cape (an open sheet over the back, its top edge at the
/// neck) and a hooded top (torso plus a hood closed at the crown).
pub fn synth_garments(body: &[Point3], s: &Skeleton) -> Vec<Garment> {
    let all: Vec<usize> = (0..16).collect();
    let (hips, neck, head) = (joint(s, "Hips"), joint(s, "Neck"), joint(s, "Head"));
    let (la, lf, ra, rf) = (joint(s, "LeftArm"), joint(s, "LeftForeArm"), joint(s, "RightArm"), joint(s, "RightForeArm"));
    let knee = joint(s, "LeftLeg");
    let span = neck[1] - hips[1];
    let waist = hips[1] + 0.25 * span;
    let collar = neck[1] - 0.08 * span;
    let mut out = Vec::new();
    // tee
    let t = loft(&torso(body, s, waist, collar, 14, &all), true);
    let (p, tr) = merge(vec![t, sleeve(body, la, lf, 0.05, 0.55, 6, 0.015), sleeve(body, ra, rf, 0.05, 0.55, 6, 0.015)]);
    out.push(Garment { name: "tee", positions: p, tris: tr, neck_opening: true });
    // skirt: from the hips to the knees, round both legs
    let mut rings = Vec::new();
    let mut last = None;
    for i in 0..=10 {
        let y = hips[1] + 0.02 - (hips[1] + 0.02 - knee[1]) * i as f32 / 10.0;
        let r = trunk_ring(body, y, neck[0], 0.4, 0.02).or(last).expect("a skirt ring");
        last = Some(r);
        rings.push(ellipse(r.0, y, r.1, r.2, r.3, &all));
    }
    let (p, tr) = loft(&rings, true);
    out.push(Garment { name: "skirt", positions: p, tris: tr, neck_opening: false });
    // cape: the back half of the torso rings (z behind the centre), an
    // open sheet from the collar down to the hips
    let back: Vec<usize> = (8..=16).map(|i| i % 16).collect();
    let (p, tr) = loft(&torso(body, s, hips[1] + 0.1 * span, collar, 12, &back), false);
    out.push(Garment { name: "cape", positions: p, tris: tr, neck_opening: true });
    // hooded top: the torso and a hood round the head, open at the neck,
    // closed at the crown
    let t = loft(&torso(body, s, waist, collar, 14, &all), true);
    let hood_r = 0.6 * (head[1] - neck[1]).max(0.05) + 0.03;
    let mut hood_rings: Vec<Vec<Point3>> = (0..=6)
        .map(|i| {
            let y = neck[1] + (head[1] + 0.8 * hood_r - neck[1]) * i as f32 / 6.0;
            ellipse(head[0], y, head[2] - 0.01, hood_r, hood_r, &all)
        })
        .collect();
    let crown = [head[0], head[1] + 1.1 * hood_r, head[2] - 0.01];
    let (mut hp, mut ht) = loft(&hood_rings, true);
    let c = hp.len() as u32;
    hp.push(crown);
    let top = (hood_rings.len() - 1) * 16;
    for k in 0..16 {
        ht.push([(top + k) as u32, c, (top + (k + 1) % 16) as u32]);
    }
    hood_rings.clear();
    let (p, tr) = merge(vec![t, (hp, ht)]);
    out.push(Garment { name: "hooded", positions: p, tris: tr, neck_opening: true });
    out
}
