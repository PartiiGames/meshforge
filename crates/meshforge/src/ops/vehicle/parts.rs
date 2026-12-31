//! Everything fixed to the body: mirrors, handles, plates, lamps, axles,
//! and the optional parts.

use super::cabin::{Cabin, GLASS};
use super::layout::{at, Build, Lay, Style};
use super::shell::{add, cross, norm, Look, Mat, Shell, Uv, P3};
use super::wheel::{wheel, Detail, Spec};
use super::tub::{paint, trim, Tub, BLACK, CHROME, PLASTIC, WHITE};

/// Middle of the lens patch in the atlas, pixels.
const LENS: [f32; 2] = [at::LENS[0] + 44.0, at::LENS[1] + 22.0];

const REFLECTOR: P3 = [0.60, 0.012, 0.008];

pub(super) const X: P3 = [1.0, 0.0, 0.0];
pub(super) const Y: P3 = [0.0, 1.0, 0.0];
pub(super) const Z: P3 = [0.0, 0.0, 1.0];

pub(super) fn chrome(tag: &'static str) -> Look {
    Look {
        mat: Mat::Trim,
        tag,
        color: CHROME,
        uv: Uv::Flat(at::DISC, 10.0),
    }
}

pub(super) fn parts(b: &mut Shell, l: &Lay, t: &Tub, c: &Cabin) {
    let (v0, f0) = (b.pos.len(), b.faces.len());
    let s = &l.s;
    if matches!(s.build, Build::Bus | Build::Truck) {
        super::extra::tall_mirror(b, l);
    } else {
        door_mirror(b, l);
    }
    if !l.far {
        // Door handles.
        for w in s.doors.windows(2) {
            let z = w[1] + 0.13;
            let y = l.shoulder.at(z) - 0.125;
            let x = l.width(z) - 0.016;
            let ring = |z: f32, k: f32| -> Vec<P3> {
                [[1.0f32, 0.45f32], [0.3, 1.0], [-1.0, 1.0], [-1.0, -1.0], [0.3, -1.0], [1.0, -0.45]]
                    .iter()
                    .map(|q| [x + 0.027 * q[0].min(k), y + 0.018 * q[1] * k, z])
                    .collect()
            };
            let ends = [ring(z - 0.105, 0.5), ring(z - 0.088, 1.0), ring(z + 0.088, 1.0), ring(z + 0.105, 0.5)];
            b.loft(&ends, chrome("handles"));
        }
    }
    b.mirror_since(v0, f0);

    // On the middle plane.
    axles(b, l);
    let plate = Look {
        mat: Mat::Trim,
        tag: "plates",
        color: WHITE,
        uv: Uv::Given,
    };
    // The cab of a truck has its box behind it.
    let ends = if s.build == Build::Truck { 1 } else { 2 };
    for rear in [false, true].into_iter().take(ends) {
        let row = match (l.far, rear) {
            (true, false) => 1.60,
            (true, true) => 2.45,
            (false, false) => 3.45,
            (false, true) => 5.80,
        };
        let c = if rear { t.grid[0].len() as f32 - 1.001 } else { 0.001 };
        let (p, n) = t.at(c, row);
        let n = norm([0.0, n[1] * 0.4, n[2]]);
        let up = cross(n, X);
        let up = if up[1] < 0.0 { [-up[0], -up[1], -up[2]] } else { up };
        // In a sunk mouth it sits on the grille.
        let (out, deep) = if s.mouth && !rear { (-0.037, 0.022) } else { (0.004, 0.012) };
        let at0 = add([0.0, p[1], p[2]], n, out);
        let f0 = b.faces.len();
        b.block(at0, [X, up, n], [0.25, 0.056, deep], if l.far { 0.0 } else { 0.004 }, plate);
        // The whole picture on the front, its border on the edges.
        for f in f0..b.faces.len() {
            let side = if rear { -1.0 } else { 1.0 };
            let r = at::PLATE;
            let px = b.faces[f].v.iter().map(|&v| {
                let p = b.pos[v as usize];
                let y = p[1] - at0[1];
                [
                    r[0] + r[2] * (0.5 + side * p[0] / 0.52),
                    r[1] + r[3] * (0.5 - y / 0.125).clamp(0.02, 0.98),
                ]
            });
            let px = px.collect();
            b.faces[f].px = px;
        }
    }
    if l.far {
        return;
    }
    // Exhaust tips and lenses, both sides.
    let (v0, f0) = (b.pos.len(), b.faces.len());
    if matches!(s.build, Build::Car | Build::Sports) {
        // Clear of the bumper above them.
        let end = t.at(t.col_at(0.5, 2.0, true), 2.0).0[2];
        let y = t.at(t.col_at(0.5, 1.0, true), 1.0).0[1] + 0.052;
        let tip = |b: &mut Shell, z: f32, r: f32, look: Look| {
            b.rod(&[[0.5, y, end + 0.15 + r], [0.5, y, z]], r, 10, Y, look);
        };
        tip(b, end - 0.030, 0.046, chrome("exhaust"));
        tip(b, end - 0.0325, 0.036, trim("exhaust", BLACK));
        if s.mouth {
            // Twin pipes.
            let v0 = b.pos.len();
            tip(b, end - 0.030, 0.046, chrome("exhaust"));
            tip(b, end - 0.0325, 0.036, trim("exhaust", BLACK));
            b.map_since(v0, |p| [p[0] - 0.115, p[1], p[2]]);
        }
        // Reflectors in the bumper's dark strip.
        let (p, n) = t.at(t.col_at(0.53, 3.3, true), 3.3);
        let u = norm(cross(Y, n));
        b.block(p, [u, cross(n, u), n], [0.115, 0.013, 0.007], 0.0, trim("reflectors", REFLECTOR));
    }
    // Two lenses in each headlight.
    let m = t.nose as f32 - 3.0;
    for (s, r) in [(0.27f32, 0.037f32), (0.57, 0.033)] {
        let (p, n) = t.at(m + 3.0 * s, 6.4);
        let d = norm(add(n, Z, 0.35));
        let u = norm(cross(Y, d));
        let v = cross(d, u);
        let ring = |z: f32, r: f32| -> Vec<P3> {
            (0..8)
                .map(|i| {
                    let (sn, cs) = super::shell::sincos(std::f32::consts::TAU * (i as f32 + 0.5) / 8.0);
                    add(add(add(p, d, z), u, cs * r), v, sn * r)
                })
                .collect()
        };
        let f1 = b.faces.len();
        let glow = Look {
            mat: Mat::Lights,
            tag: "headlights",
            color: WHITE,
            uv: Uv::Given,
        };
        b.loft(&[ring(-0.060, r), ring(-0.019, r), ring(-0.012, 0.7 * r)], glow);
        // The picture's lens, round its middle.
        for f in f1..b.faces.len() {
            let px = b.faces[f].v.iter().map(|&i| {
                let q = super::shell::sub(b.pos[i as usize], p);
                let (x, y) = (super::shell::dot(q, u), super::shell::dot(q, v));
                let z = super::shell::dot(q, d);
                let k = 13.0 / r * (1.0 - 4.0 * z);
                [LENS[0] + x * k, LENS[1] - y * k]
            });
            let px = px.collect();
            b.faces[f].px = px;
        }
    }
    b.mirror_since(v0, f0);
    wipers(b, c);
    if !matches!(s.build, Build::Car | Build::Sports) {
        return;
    }
    // Aerial: a small fin at the back of the roof.
    let z = s.roof_z[0] + 0.32;
    let y = l.roof() - 0.020;
    let ring = |z: f32, w: f32, h: f32| -> Vec<P3> {
        vec![[w, y - 0.02, z], [0.3 * w, y + h, z - 0.35 * h], [-0.3 * w, y + h, z - 0.35 * h], [-w, y - 0.02, z]]
    };
    b.loft(
        &[ring(z + 0.08, 0.008, 0.0), ring(z, 0.022, 0.024), ring(z - 0.07, 0.016, 0.026)],
        paint("aerial", Uv::Flat(at::PLAIN, 24.0)),
    );
}

/// Two wipers along the foot of the windscreen.
pub(super) fn wipers(b: &mut Shell, c: &Cabin) {
    let g = &c.grid;
    for (i, x) in [(0usize, 0.02f32), (1, -0.56)] {
        // Along the foot of the windscreen, just off the glass.
        let q = |[r0, r1]: [usize; 2], x: f32, h: f32, off: f32| -> P3 {
            let a = x.abs();
            let (low, up) = (&g[r0], &g[r1]);
            let j = (0..low.len() - 1)
                .find(|&j| low[j + 1][0] >= a)
                .unwrap_or(0);
            let u = (a - low[j][0]) / (low[j + 1][0] - low[j][0]).max(1e-4);
            let low = super::shell::mix(low[j], low[j + 1], u);
            let up = super::shell::mix(up[j], up[j + 1], u);
            let p = super::shell::mix(low, up, h);
            [x, p[1] + off, p[2] + off]
        };
        // It starts inside the frame under the glass, which holds it: the
        // glass itself is sunk and the arm hangs over it.
        let foot = q([1, 2], x - 0.03, 0.5, -0.004);
        let path = [foot, q([2, 3], x + 0.27, 0.09, 0.004), q([2, 3], x + 0.54, 0.12, 0.004)];
        b.rod(&path, 0.007, 4, Y, trim("wipers", BLACK));
        let _ = i;
    }
}

/// Door mirrors: a foot that widens into the door, and a rounded pod.
fn door_mirror(b: &mut Shell, l: &Lay) {
    let s = &l.s;
    let z = s.belt_z[1] - 0.42;
    // The sports car's upper edge lies further in.
    let w = l.width(z) - if s.build == Build::Sports { 0.10 } else { 0.06 };
    let y = l.shoulder.at(z);
    if !l.far {
        let foot = |x: f32, y: f32, hy: f32, hz: f32| -> Vec<P3> {
            [[0.5, 1.0], [1.0, 0.0], [0.5, -1.0], [-0.5, -1.0], [-1.0, 0.0], [-0.5, 1.0]]
                .iter()
                .map(|q| [x, y + q[1] * hy, z + q[0] * hz])
                .collect()
        };
        let rings = [
            foot(w - 0.07, y - 0.005, 0.030, 0.085),
            foot(w + 0.01, y + 0.035, 0.020, 0.055),
            foot(w + 0.09, y + 0.080, 0.018, 0.034),
        ];
        b.loft(&rings, trim("mirrors", PLASTIC));
    }
    let ax = norm([1.0, 0.0, -0.16]);
    let az = [0.16f32, 0.0, 1.0];
    let az = norm(az);
    let cm = [w + 0.115, y + 0.115, z + 0.005];
    let pod = |u: f32, k: f32, m: f32| -> Vec<P3> {
        // An egg-shaped section, blunt to the rear.
        let h = [
            [0.0, 1.0],
            [0.55, 0.86],
            [0.92, 0.45],
            [0.92, -0.45],
            [0.55, -0.86],
            [0.0, -1.0],
            [-0.55, -0.94],
            [-0.64, -0.8],
            [-0.64, 0.8],
            [-0.55, 0.94],
        ];
        h.iter()
            .map(|q| add(add(add(cm, ax, u), Y, q[1] * 0.066 * k * s.mirror), az, q[0] * 0.075 * m))
            .collect()
    };
    let look = paint("mirrors", Uv::Flat(at::PLAIN, 24.0));
    if l.far {
        // Foot and pod in one: a drop that grows out of the door.
        let ring = |u: f32, y: f32, k: f32| -> Vec<P3> {
            [[0.0, 1.0], [0.9, 0.5], [0.9, -0.5], [0.0, -1.0], [-0.64, -0.75], [-0.64, 0.75]]
                .iter()
                .map(|q| add(add(add(cm, ax, u), Y, y + q[1] * 0.066 * k * s.mirror), az, q[0] * 0.075 * k))
                .collect()
        };
        b.loft(&[ring(-0.23, if s.build == Build::Sports { -0.115 } else { -0.085 }, 0.30), ring(-0.085, 0.0, 1.0), ring(0.095, 0.0, 0.80)], look);
    } else {
        let rings = [
            pod(-0.100, 0.55, 0.60),
            pod(-0.084, 0.86, 0.90),
            pod(-0.045, 1.0, 1.0),
            pod(0.035, 1.0, 0.95),
            pod(0.080, 0.82, 0.76),
            pod(0.100, 0.46, 0.42),
        ];
        b.loft(&rings, look);
    }
    if !l.far {
        let back = add(add(cm, az, -0.047), ax, -0.008);
        b.block(back, [ax, Y, az], [0.074, 0.047 * s.mirror, 0.005], 0.004, GLASS);
    }
}

/// Axles: a beam from hub to hub and a post up into the body.
pub(super) fn axles(b: &mut Shell, l: &Lay) {
    let s = &l.s;
    for (i, &z) in s.axle.iter().enumerate() {
        let hub = l.hub(i);
        let x1 = s.outer[i] - 0.62 * l.wheel_wide(i);
        let path = [[-x1, hub, z], [x1, hub, z]];
        b.rod(&path, 0.032, l.n(8, 4), Y, trim("axles", BLACK));
        let top = s.post[i];
        let (lo, hi) = (hub.min(top) - 0.02, hub.max(top) + 0.02);
        b.cube(
            [0.0, 0.5 * (lo + hi), z],
            [0.09, 0.5 * (hi - lo), 0.05],
            0.0,
            trim("axles", BLACK),
        );
    }
}

/// Whether the roof is so long that a spare wheel fits between two bars.
fn long(s: &Style) -> bool {
    s.roof_z[1] - s.roof_z[0] > 3.0
}

/// Two rails along the roof on feet, and bars across.
pub(super) fn rack(b: &mut Shell, l: &Lay) {
    let s = &l.s;
    let roof = l.top();
    // On a long, flat roof its feet stand further in.
    let x = s.roof_half - if long(s) { 0.26 } else { 0.14 };
    let (z0, z1) = (s.roof_z[0] + 0.24, s.roof_z[1] - 0.22);
    let y = roof + 0.045;
    let look = trim("roof_rack", PLASTIC);
    for sx in [-x, x] {
        let path = [[sx, y - 0.095, z1 + 0.05], [sx, y, z1 - 0.03], [sx, y, z0 + 0.03], [sx, y - 0.095, z0 - 0.05]];
        b.rod(&path, 0.018, l.n(6, 3), X, look);
    }
    let n = l.n(4, 2);
    for i in 0..n {
        let z = z1 - 0.08 + (z0 - z1 + 0.16) * i as f32 / (n - 1) as f32;
        b.cube([0.0, y + 0.012, z], [x + 0.03, 0.011, 0.026], if l.far { 0.0 } else { 0.008 }, chrome("roof_rack"));
    }
}

/// A wing on two posts: over the boot's edge, or over the roof's of what
/// has no boot.
pub(super) fn spoiler(b: &mut Shell, l: &Lay) {
    let mut z = 0.17 - l.nose();
    let mut w = l.width(z) - 0.20;
    let mut y = l.shoulder.at(z) + 0.17;
    if !matches!(l.s.build, Build::Car | Build::Sports | Build::Pickup) {
        z = l.s.roof_z[0] + 0.16;
        w = l.s.roof_half - 0.04;
        y = l.top() + 0.13;
    }
    let look = paint("spoiler", Uv::Flat(at::PLAIN, 24.0));
    let ring = |x: f32, y: f32, k: f32| -> Vec<P3> {
        [
            [0.085, -0.004],
            [0.060, 0.012],
            [-0.02, 0.014],
            [-0.10, 0.034],
            [-0.105, 0.024],
            [-0.02, -0.010],
        ]
        .iter()
        .map(|q| [x, y + q[1] * k, z + q[0] * k])
        .collect()
    };
    let mut rings = vec![
        ring(-w, y - 0.03, 0.7),
        ring(-w + 0.09, y, 1.0),
        ring(w - 0.09, y, 1.0),
        ring(w, y - 0.03, 0.7),
    ];
    if l.far {
        rings = vec![ring(-w, y, 1.0), ring(w, y, 1.0)];
    }
    b.loft(&rings, look);
    for x in [-0.42, 0.42] {
        b.cube([x, y - 0.10, z], [0.011, 0.105, 0.045], if l.far { 0.0 } else { 0.006 }, trim("spoiler", PLASTIC));
    }
}

/// A fifth wheel lying on the roof or its rack.
pub(super) fn spare(b: &mut Shell, l: &Lay, design: u32, rack: bool) {
    let (v0, f0) = (b.pos.len(), b.faces.len());
    // The style's own size, whatever the road wheels: it must fit the roof.
    let detail = if l.far { Detail::Least } else { Detail::Mid };
    let spec = Spec { r: l.s.wheel_r, w: l.s.wheel_w, rim: l.s.rim, twin: false, pale: l.s.build != Build::Car };
    wheel(b, spec, design, detail);
    // A short roof curves down more towards its ends.
    let low = if l.s.build == Build::Car || l.s.slab > 0.0 {
        0.0
    } else {
        let e = ((0.5 * (l.s.roof_z[1] - l.s.roof_z[0]) - 0.16) / 0.60).min(1.0);
        0.045 * (1.0 - e * (2.0 - e))
    };
    let y = l.top() + 0.5 * l.s.wheel_w + if rack { 0.06 } else { -0.012 - low - if l.s.build == Build::Car { 0.0 } else { 0.02 } };
    let z = if rack && long(&l.s) {
        // On the front bar.
        l.s.roof_z[1] - 0.22 - 0.08 - 0.5 * l.s.wheel_r
    } else {
        0.5 * (l.s.roof_z[0] + l.s.roof_z[1])
    };
    // The axle turns from +X to +Y.
    b.map_since(v0, |p| [-p[1], p[0] + y, p[2] + z]);
    for f in &mut b.faces[f0..] {
        f.look.tag = "spare_wheel";
    }
}
