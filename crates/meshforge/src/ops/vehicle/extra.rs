//! What only one style has: the van's doors, the bus's doors, sign and
//! mirrors, the truck's frame and box, the tractor's bonnet and engine.
//!
//! Every part is closed and reaches into what holds it.

use super::cabin::{cabin, GLASS};
use super::layout::{at, Lay, Rect};
use super::parts::{axles, chrome, wipers, X, Y, Z};
use super::shell::{add, dot, lerp, sincos, sub, Look, Mat, Shell, Uv, P2, P3};
use super::tub::{paint, trim, BLACK, PLASTIC, WHITE};

const AXES: [P3; 3] = [X, Y, Z];
const AMBER: P3 = [0.85, 0.36, 0.03];
/// The box of a truck, units on a roof.
const PALE: P3 = [0.74, 0.75, 0.76];
const FLAT: Uv = Uv::Flat(at::PLAIN, 24.0);

/// A block whose two large faces, across `ax[2]`, show a place in the atlas.
fn panel(b: &mut Shell, c: P3, ax: [P3; 3], h: P3, r: Rect, look: Look) {
    let f0 = b.faces.len();
    let given = Look {
        uv: Uv::Given,
        ..look
    };
    b.block(c, ax, h, 0.0, given);
    for f in f0..b.faces.len() {
        let px = b.faces[f].v.iter().map(|&v| {
            let q = sub(b.pos[v as usize], c);
            // Smaller at the back, so the narrow sides show a little too.
            let k = 0.47 * (0.9 + 0.1 * dot(q, ax[2]) / h[2]);
            [
                r[0] + r[2] * (0.5 + k * dot(q, ax[0]) / h[0]),
                r[1] + r[3] * (0.5 - k * dot(q, ax[1]) / h[1]),
            ]
        });
        let px = px.collect();
        b.faces[f].px = px;
    }
}

/// A curved sheet over a wheel: from `x[0]` to `x[1]`, about `(y, z)`, from
/// angle `a[0]` to `a[1]` (0: up, positive: to the front).
fn fender(b: &mut Shell, x: P2, c: P2, r: f32, a: P2, n: usize, look: Look) {
    let rings: Vec<Vec<P3>> = (0..=n)
        .map(|i| {
            let (s, k) = sincos(lerp(a[0], a[1], i as f32 / n as f32));
            [[x[0], r], [x[1], r], [x[1], r + 0.035], [x[0], r + 0.035]]
                .iter()
                .map(|q| [q[0], c[0] + k * q[1], c[1] + s * q[1]])
                .collect()
        })
        .collect();
    b.loft(&rings, look);
}

fn lamp(tag: &'static str) -> Look {
    Look {
        mat: Mat::Lights,
        tag,
        color: WHITE,
        uv: Uv::Given,
    }
}

/// How far out the skin of the cabin is at a share of its height.
fn cabin_x(l: &Lay, t: f32) -> f32 {
    lerp(l.s.belt_half, l.s.roof_half, t)
}

/// The left one of two tall mirrors on arms; the caller mirrors it.
pub(super) fn tall_mirror(b: &mut Shell, l: &Lay) {
    let s = &l.s;
    let z = s.belt_z[1] - 0.10;
    let x = s.half + 0.17;
    let y = l.at_cabin(0.52);
    let root = |t: f32| [cabin_x(l, t) - 0.05, l.at_cabin(t), s.belt_z[1] - 0.52];
    let black = trim("mirrors", PLASTIC);
    let r = if l.far { 0.022 } else { 0.014 };
    b.rod(&[root(0.80), [x, y + 0.17, z]], r, l.n(6, 3), Y, black);
    if !l.far {
        b.rod(&[root(0.22), [x, y - 0.17, z]], r, 6, Y, black);
    }
    let ax = [[0.990, 0.0, -0.141], Y, [0.141, 0.0, 0.990]];
    let bevel = if l.far { 0.0 } else { 0.03 };
    b.block([x, y, z], ax, [0.10, 0.20, 0.045], bevel, black);
    if !l.far {
        b.block(
            add([x, y, z], ax[2], -0.046),
            ax,
            [0.080, 0.175, 0.005],
            0.0,
            GLASS,
        );
    }
}

pub(super) fn sports(b: &mut Shell, l: &Lay) {
    // Skirts between the wheels.
    let s = &l.s;
    let (z0, z1) = (s.axle[1] + l.block + 0.02, s.axle[0] - l.block - 0.02);
    for x in [-1.0, 1.0] {
        b.cube(
            [x * (s.half - 0.045), s.floor + 0.012, 0.5 * (z0 + z1)],
            [0.060, 0.022, 0.5 * (z1 - z0)],
            if l.far { 0.0 } else { 0.010 },
            trim("body", PLASTIC),
        );
    }
}

pub(super) fn pickup(b: &mut Shell, l: &Lay) {
    // Running boards and a tow bar.
    let y = l.s.floor + 0.02;
    let hook = l.sill(l.s.tail) + 0.02;
    let (z0, z1) = (l.s.axle[1] + l.block + 0.06, l.s.axle[0] - l.block - 0.06);
    for x in [-0.90, 0.90] {
        b.cube(
            [x, y, 0.5 * (z0 + z1)],
            [0.085, 0.028, 0.5 * (z1 - z0)],
            if l.far { 0.0 } else { 0.012 },
            trim("body", PLASTIC),
        );
    }
    if l.far {
        return;
    }
    b.cube(
        [0.0, hook, l.s.tail + 0.02],
        [0.05, 0.035, 0.12],
        0.0,
        trim("body", BLACK),
    );
    // Ribs along the floor of the bed, and a handle on the flap.
    let s = &l.s;
    let floor = l.arch_y + l.arch_r + 0.03;
    let (z0, z1) = (s.tail + 0.20, s.axle[1] + l.block - 0.08);
    for i in -3..=3i32 {
        let x = 0.21 * i as f32;
        let c = [x, floor, 0.5 * (z0 + z1)];
        b.cube(
            c,
            [0.045, 0.012, 0.5 * (z1 - z0)],
            0.0,
            trim("bed", [0.045, 0.046, 0.05]),
        );
    }
    let y = l.shoulder.at(s.tail) - 0.13;
    b.cube(
        [0.0, y, s.tail + 0.062],
        [0.13, 0.026, 0.016],
        0.0,
        trim("handles", BLACK),
    );
}

pub(super) fn van(b: &mut Shell, l: &Lay) {
    let s = &l.s;
    // The rear doors meet in a bar between their windows, which bend where
    // it does (see `cabin`).
    let rings: Vec<Vec<P3>> = [(0.02, 0.0), (0.48, 0.026), (0.90, 0.0)]
        .into_iter()
        .map(|(t, out)| {
            let z = lerp(s.belt_z[0], s.roof_z[0], t) - 0.26 * t * (1.0 - t) - out;
            let y = l.at_cabin(t);
            [[0.03, 0.03], [0.03, -0.006], [-0.03, -0.006], [-0.03, 0.03]]
                .iter()
                .map(|q| [q[0], y, z + q[1]])
                .collect()
        })
        .collect();
    b.loft(&rings, paint("body", FLAT));
    if l.far {
        return;
    }
    let y = l.shoulder.at(s.tail) - 0.22;
    b.cube(
        [0.11, y, s.tail + 0.030],
        [0.055, 0.020, 0.016],
        0.006,
        trim("handles", BLACK),
    );
    let (v0, f0) = (b.pos.len(), b.faces.len());
    // The sliding door's rail and handle.
    let (z0, z1) = (-2.20, -0.86);
    b.cube(
        [s.half - 0.022, 1.075, 0.5 * (z0 + z1)],
        [0.024, 0.014, 0.5 * (z1 - z0)],
        0.005,
        trim("handles", BLACK),
    );
    b.cube(
        [s.half - 0.010, 1.00, 0.24],
        [0.026, 0.018, 0.085],
        0.006,
        trim("handles", BLACK),
    );
    // Hinges of the rear doors.
    for y in [0.62, 0.98] {
        b.cube(
            [s.half - 0.10, y, s.tail + 0.045],
            [0.030, 0.035, 0.030],
            0.0,
            paint("body", FLAT),
        );
    }
    b.mirror_since(v0, f0);
}

pub(super) fn bus(b: &mut Shell, l: &Lay) {
    let s = &l.s;
    let bevel = |x: f32| if l.far { 0.0 } else { x };
    let black = trim("doors", BLACK);
    // Two doors, on the right.
    let (low, high) = (s.floor + 0.07, l.at_cabin(0.80));
    let (cy, hy) = (0.5 * (low + high), 0.5 * (high - low));
    let glass = Look {
        tag: "doors",
        ..GLASS
    };
    for z in [4.05, -0.10] {
        b.cube([-(s.half - 0.055), cy, z], [0.070, hy, 0.62], 0.0, black);
        for side in [-1.0f32, 1.0] {
            let c = [-(s.half - 0.05), cy, z + side * 0.295];
            b.cube(c, [0.074, hy - 0.07, 0.250], 0.0, glass);
            if !l.far {
                // A grip.
                let c = [-(s.half + 0.030), cy - 0.05, z + side * 0.075];
                b.cube(c, [0.012, 0.24, 0.012], 0.0, chrome("doors"));
            }
        }
    }
    // The sign over the windscreen, blank blocks where words would be.
    let y = l.at_cabin(0.845);
    let hy = 0.075 * (l.roof() - l.shoulder.at(0.0));
    let z = lerp(s.belt_z[1], s.roof_z[1], 0.845) - 0.035;
    b.cube(
        [0.0, y, z],
        [0.80, hy, 0.075],
        bevel(0.02),
        trim("sign", BLACK),
    );
    if !l.far {
        let mut x = 0.53;
        for w in [0.10, 0.05, 0.16, 0.09, 0.13] {
            x -= w;
            b.cube(
                [x, y, z + 0.072],
                [w - 0.018, 0.42 * hy, 0.008],
                0.0,
                trim("sign", AMBER),
            );
            x -= w;
        }
    }
    // Units on the roof.
    let top = l.roof();
    for (z, h) in [(-1.9, [0.72, 0.13, 1.15]), (2.5, [0.55, 0.09, 0.55])] {
        b.cube(
            [0.0, top + h[1] - 0.05, z],
            h,
            bevel(0.05),
            trim("roof_units", PALE),
        );
    }
    // The engine's grille at the back.
    let vent = Look {
        mat: Mat::Trim,
        ..lamp("grille")
    };
    let c = [0.0, 0.80, s.tail + 0.020];
    let vent = Look {
        color: [0.10, 0.10, 0.105],
        ..vent
    };
    panel(
        b,
        c,
        [[-1.0, 0.0, 0.0], Y, [0.0, 0.0, -1.0]],
        [0.62, 0.11, 0.030],
        at::VENT,
        vent,
    );
    if l.far {
        return;
    }
    // Marker lamps along the sides.
    let (v0, f0) = (b.pos.len(), b.faces.len());
    for z in [1.55, -1.60, -4.6] {
        b.cube(
            [l.width(z) - 0.012, 0.66, z],
            [0.018, 0.022, 0.05],
            0.0,
            trim("reflectors", AMBER),
        );
    }
    b.mirror_since(v0, f0);
}

pub(super) fn truck(b: &mut Shell, l: &Lay) {
    let s = &l.s;
    let bevel = |x: f32| if l.far { 0.0 } else { x };
    let dark = trim("frame", PLASTIC);
    // The box.
    let (z0, z1, y0, y1, half) = (-3.42, 1.40, 1.04, 3.20, 1.15);
    let (cy, cz) = (0.5 * (y0 + y1), 0.5 * (z0 + z1));
    let (hy, hz) = (0.5 * (y1 - y0), 0.5 * (z1 - z0));
    let white = trim("box", PALE);
    b.cube([0.0, cy, cz], [half, hy, hz], bevel(0.02), white);
    // Rails round its edges.
    let rail = chrome("box");
    let (k, t) = (0.045, 0.012);
    let (v0, f0) = (b.pos.len(), b.faces.len());
    for y in [y0 + k - t, y1 - k + t] {
        b.cube([half - k + t, y, cz], [k, k, hz + t], 0.0, rail);
    }
    for z in [z0 + k - t, z1 - k + t] {
        b.cube(
            [half - k + t, cy, z],
            [k + 0.002, hy - 2.0 * k + 0.02, k + 0.002],
            0.0,
            rail,
        );
    }
    // A band in the vehicle's colour, and a thin one over it.
    let band = paint("box", FLAT);
    b.cube(
        [half - 0.02, y0 + 0.62, cz],
        [0.026, 0.20, hz - 0.10],
        0.0,
        band,
    );
    b.cube(
        [half - 0.02, y0 + 0.90, cz],
        [0.026, 0.035, hz - 0.10],
        0.0,
        band,
    );
    b.mirror_since(v0, f0);
    for y in [y0 + k - t, y1 - k + t] {
        for z in [z0 + k - t, z1 - k + t] {
            b.cube(
                [0.0, y, z],
                [half - 2.0 * k + 0.02, k - 0.002, k - 0.002],
                0.0,
                rail,
            );
        }
    }
    // The frame, and beams between it and the box.
    if l.far {
        b.cube([0.0, 0.84, -0.59], [0.445, 0.11, 2.79], 0.0, dark);
        // The guards at both sides in one, through the frame.
        let look = trim("box", [0.28, 0.285, 0.295]);
        b.cube([0.0, 0.75, -0.30], [1.04, 0.12, 0.62], 0.0, look);
    } else {
        for x in [-0.40, 0.40] {
            b.cube([x, 0.84, -0.59], [0.045, 0.11, 2.79], 0.0, dark);
        }
    }
    for i in 0..l.n(5, 2) {
        let z = lerp(z0 + 0.25, z1 - 0.25, i as f32 / (l.n(5, 2) - 1) as f32);
        b.cube([0.0, 0.99, z], [1.02, 0.065, 0.05], 0.0, dark);
    }
    // Rear lamps on a bar, with a plate; a guard below it.
    b.cube(
        [0.0, 0.90, z0 + 0.05],
        [1.08, 0.085, 0.045],
        bevel(0.01),
        dark,
    );
    b.cube(
        [0.0, 0.55, z0 + 0.10],
        [1.02, 0.055, 0.035],
        bevel(0.01),
        dark,
    );
    let back = [[-1.0, 0.0, 0.0], Y, [0.0, 0.0, -1.0]];
    let plate = Look {
        mat: Mat::Trim,
        ..lamp("plates")
    };
    panel(
        b,
        [0.0, 0.90, z0 + 0.002],
        back,
        [0.25, 0.056, 0.010],
        at::PLATE,
        plate,
    );
    for x in [-0.84, 0.84] {
        panel(
            b,
            [x, 0.90, z0 + 0.002],
            back,
            [0.17, 0.060, 0.014],
            at::TAIL,
            lamp("taillights"),
        );
        b.cube([x * 0.6, 0.71, z0 + 0.11], [0.035, 0.20, 0.03], 0.0, dark);
    }
    // Mudguards over the rear wheels.
    // No lower than what holds them.
    let c = [l.hub(1).max(0.36), s.axle[1]];
    let x1 = s.outer[1] + 0.005;
    let x0 = x1 - l.wheel_wide(1) - 0.03;
    let (v0, f0) = (b.pos.len(), b.faces.len());
    fender(
        b,
        [x0, x1],
        c,
        l.radius(1) + 0.045,
        [-1.45, 1.45],
        l.n(12, 5),
        dark,
    );
    // They hang on the frame.
    let top = c[0] + l.radius(1) + 0.055;
    b.cube(
        [0.5 * (x0 + 0.40), 0.5 * (top + 0.80), s.axle[1]],
        [
            0.5 * (x0 - 0.40) + 0.04,
            0.5 * (top - 0.80).abs() + 0.03,
            0.04,
        ],
        0.0,
        dark,
    );
    b.mirror_since(v0, f0);
    // The axle hangs on a beam between the frame's sides.
    b.cube([0.0, 0.846, s.axle[1]], [0.41, 0.043, 0.074], 0.0, dark);
    // A tank on the left, a battery box on the right, guards behind them.
    let sides = l.n(12, 6);
    b.rod(
        &[[0.66, 0.72, 1.18], [0.66, 0.72, 0.22]],
        0.235,
        sides,
        Y,
        chrome("tank"),
    );
    b.cube([-0.68, 0.74, 0.75], [0.25, 0.20, 0.40], bevel(0.02), dark);
    if l.far {
        return;
    }
    for z in [0.45, 0.95] {
        b.rod(
            &[[0.66, 0.72, z + 0.02], [0.66, 0.72, z - 0.02]],
            0.245,
            12,
            Y,
            dark,
        );
    }
    // The rear doors: a line between them, bars, hinges.
    b.cube(
        [0.0, cy, z0],
        [0.010, hy - 0.10, 0.006],
        0.0,
        trim("box", BLACK),
    );
    let (v0, f0) = (b.pos.len(), b.faces.len());
    b.cube([1.02, 0.66, -0.30], [0.02, 0.035, 0.62], 0.005, rail);
    b.cube([1.02, 0.84, -0.30], [0.02, 0.035, 0.62], 0.005, rail);
    for z in [-0.75, 0.15] {
        b.cube([1.00, 0.84, z], [0.015, 0.22, 0.03], 0.0, dark);
    }
    for x in [0.22, 0.72] {
        b.rod(
            &[[x, y0 + 0.05, z0 - 0.018], [x, y1 - 0.05, z0 - 0.018]],
            0.016,
            6,
            X,
            rail,
        );
        b.cube([x, y0 + 0.62, z0 - 0.022], [0.065, 0.022, 0.014], 0.0, rail);
    }
    for i in 0..4 {
        let y = lerp(y0 + 0.28, y1 - 0.28, i as f32 / 3.0);
        b.cube(
            [half - 0.12, y, z0 - 0.004],
            [0.07, 0.030, 0.012],
            0.0,
            rail,
        );
    }
    // Lamps at the front corners of the box, and steps up to the cab.
    b.cube(
        [1.0, y1 - 0.13, z1 + 0.002],
        [0.06, 0.022, 0.012],
        0.0,
        trim("reflectors", AMBER),
    );
    for z in [0.45, -2.7] {
        b.cube(
            [half - 0.03, y0 + 0.13, z],
            [0.036, 0.018, 0.05],
            0.0,
            trim("reflectors", AMBER),
        );
    }
    b.mirror_since(v0, f0);
}

pub(super) fn tractor(b: &mut Shell, l: &Lay) {
    let s = &l.s;
    let bevel = |x: f32| if l.far { 0.0 } else { x };
    let c = cabin(b, l);
    axles(b, l);
    let iron = trim("engine", [0.060, 0.062, 0.066]);
    let black = trim("engine", BLACK);
    let skin = paint("body", FLAT);

    // The bonnet: a rounded section that sinks and narrows to the nose.
    let section = |z: f32, w: f32, y0: f32, y1: f32| -> Vec<P3> {
        let h = y1 - y0;
        let half: &[P2] = if l.far {
            &[[1.0, 0.0], [1.0, 0.72], [0.62, 1.0]]
        } else {
            &[
                [0.97, 0.0],
                [1.0, 0.10],
                [1.0, 0.66],
                [0.93, 0.84],
                [0.76, 0.955],
                [0.42, 1.0],
            ]
        };
        let right = half.iter().map(|q| [w * q[0], y0 + h * q[1], z]);
        let left = half.iter().rev().map(|q| [-w * q[0], y0 + h * q[1], z]);
        right.chain(left).collect()
    };
    let rings = [
        section(0.30, 0.40, 0.99, 1.70),
        section(0.95, 0.385, 0.99, 1.675),
        section(1.45, 0.36, 0.99, 1.61),
        section(1.76, 0.335, 0.99, 1.52),
        section(1.86, 0.300, 1.01, 1.44),
        section(1.89, 0.265, 1.04, 1.39),
    ];
    if l.far {
        b.loft(
            &[
                rings[0].clone(),
                rings[2].clone(),
                rings[3].clone(),
                rings[5].clone(),
            ],
            skin,
        );
    } else {
        b.loft(&rings, skin);
    }
    let vent = Look {
        mat: Mat::Trim,
        color: [0.09, 0.09, 0.095],
        ..lamp("grille")
    };
    panel(
        b,
        [0.0, 1.16, 1.88],
        AXES,
        [0.21, 0.115, 0.022],
        at::VENT,
        vent,
    );
    for x in [-0.135, 0.135] {
        panel(
            b,
            [x, 1.325, 1.88],
            AXES,
            [0.085, 0.042, 0.022],
            at::HEAD,
            lamp("headlights"),
        );
    }

    // Engine, gearbox, front carrier with its weights.
    b.cube([0.0, 0.83, 0.85], [0.24, 0.20, 0.80], bevel(0.03), iron);
    b.cube([0.0, 0.86, -0.62], [0.27, 0.27, 0.72], bevel(0.05), iron);
    b.cube([0.0, 0.86, 1.72], [0.25, 0.10, 0.22], 0.0, iron);
    for i in 0..l.n(5, 1) {
        let x = if l.far { 0.0 } else { 0.11 * (i as f32 - 2.0) };
        let w = if l.far { 0.27 } else { 0.050 };
        b.cube([x, 0.80, 1.90], [w, 0.17, 0.10], bevel(0.02), black);
    }
    // The rear axle's housing.
    let hub = l.hub(1);
    let x = s.outer[1] - 0.75 * l.wheel_wide(1);
    b.rod(
        &[[-x, hub, s.axle[1]], [x, hub, s.axle[1]]],
        0.12,
        l.n(10, 5),
        Y,
        iron,
    );
    // The front one is a beam.
    b.cube(
        [0.0, l.hub(0), s.axle[0]],
        [0.54, 0.055, 0.075],
        bevel(0.02),
        iron,
    );

    // The cab's floor and roof.
    b.cube([0.0, 1.07, -0.42], [0.60, 0.075, 0.86], bevel(0.02), black);
    let (z0, z1) = (s.roof_z[0], s.roof_z[1]);
    let y = l.roof() - 0.045;
    b.cube(
        [0.0, y, 0.5 * (z0 + z1) + 0.02],
        [0.70, 0.085, 0.5 * (z1 - z0) + 0.10],
        bevel(0.045),
        paint("roof", FLAT),
    );

    // Mudguards beside the cab.
    let c1 = [hub.max(0.72), s.axle[1]];
    let r = l.radius(1) + 0.055;
    let x1 = s.outer[1] - 0.02;
    let (v0, f0) = (b.pos.len(), b.faces.len());
    let arc: P2 = [-1.60, 0.95];
    fender(
        b,
        [0.56, x1],
        c1,
        r,
        arc,
        l.n(14, 6),
        paint("fenders", FLAT),
    );
    // Their inner sides close the gap to the cab.
    let n = l.n(14, 6);
    let rings: Vec<Vec<P3>> = (0..=n)
        .map(|i| {
            let (sn, cs) = sincos(lerp(arc[0] + 0.02, arc[1] - 0.02, i as f32 / n as f32));
            let q = |x: f32, r: f32| [x, c1[0] + cs * r, c1[1] + sn * r];
            // They run out to the front.
            let t = i as f32 / n as f32;
            let inner = r * lerp(0.62, 0.94, ((t - 0.65) / 0.35).max(0.0));
            vec![
                q(0.58, inner),
                q(0.62, inner),
                q(0.62, r + 0.010),
                q(0.58, r + 0.010),
            ]
        })
        .collect();
    b.loft(&rings, paint("fenders", FLAT));
    // Tail lamps on them.
    let (sn, cs) = sincos(-1.12);
    let p = [
        0.5 * (0.62 + x1),
        c1[0] + cs * (r + 0.035),
        c1[1] + sn * (r + 0.035),
    ];
    let ax = [[-1.0, 0.0, 0.0], [0.0, -sn, cs], [0.0, cs, sn]];
    panel(b, p, ax, [0.13, 0.055, 0.025], at::TAIL, lamp("taillights"));
    // Steps under the doors, on a side plate.
    if l.far {
        b.cube([0.66, 0.78, 0.26], [0.09, 0.26, 0.12], 0.0, black);
    } else {
        b.cube([0.585, 0.80, 0.26], [0.018, 0.30, 0.13], 0.0, black);
        for y in [0.52, 0.76, 1.00] {
            b.cube([0.66, y, 0.26], [0.09, 0.014, 0.12], 0.0, iron);
        }
        // Lamps on the roof.
        panel(
            b,
            [0.52, y + 0.005, z1 + 0.118],
            AXES,
            [0.085, 0.040, 0.020],
            at::LENS,
            lamp("headlights"),
        );
        // Lower links behind.
        b.cube([0.235, 0.61, -1.62], [0.030, 0.035, 0.36], 0.0, iron);
    }
    // Mirrors on arms.
    let y = l.at_cabin(0.62);
    let arm = [
        [cabin_x(l, 0.8) - 0.06, l.at_cabin(0.8), 0.02],
        [0.86, y + 0.10, 0.36],
    ];
    b.rod(
        &arm,
        if l.far { 0.02 } else { 0.012 },
        l.n(6, 3),
        Y,
        trim("mirrors", PLASTIC),
    );
    b.cube(
        [0.86, y, 0.36],
        [0.075, 0.13, 0.025],
        bevel(0.012),
        trim("mirrors", PLASTIC),
    );
    if !l.far {
        b.cube([0.86, y, 0.334], [0.060, 0.112, 0.004], 0.0, GLASS);
    }
    b.mirror_since(v0, f0);

    // The hitch.
    b.cube([0.0, 0.62, -1.62], [0.055, 0.045, 0.38], bevel(0.01), black);
    // The exhaust beside the bonnet, the intake on the other side.
    let n = l.n(10, 5);
    let pipe = |b: &mut Shell, x: f32, y: P2, r: f32, look: Look| {
        b.rod(&[[x, y[0], 0.62], [x, y[1], 0.62]], r, n, X, look);
    };
    pipe(b, -0.44, [1.12, 2.62], 0.032, chrome("exhaust"));
    pipe(b, -0.44, [1.50, 2.12], 0.066, trim("exhaust", PLASTIC));
    b.cube(
        [-0.40, 1.18, 0.62],
        [0.07, 0.05, 0.05],
        0.0,
        trim("exhaust", PLASTIC),
    );
    // Openings in the sides of the bonnet.
    for side in [-1.0f32, 1.0] {
        let ax = [[0.0, 0.0, -side], Y, [side, 0.0, 0.0]];
        panel(
            b,
            [side * 0.366, 1.21, 1.16],
            ax,
            [0.24, 0.13, 0.018],
            at::VENT,
            vent,
        );
    }
    pipe(b, 0.44, [1.12, 1.86], 0.040, trim("engine", PLASTIC));
    pipe(b, 0.44, [1.84, 2.00], 0.080, trim("engine", PLASTIC));
    b.cube(
        [0.40, 1.18, 0.62],
        [0.07, 0.05, 0.05],
        0.0,
        trim("engine", PLASTIC),
    );
    if l.far {
        return;
    }
    for side in [-1.0f32, 1.0] {
        // Filters on the engine.
        b.rod(
            &[[side * 0.29, 0.98, 0.72], [side * 0.29, 0.76, 0.72]],
            0.055,
            8,
            X,
            iron,
        );
    }
    // A beacon.
    let top = l.top() - 0.03;
    b.rod(
        &[[-0.52, top, -1.02], [-0.52, top + 0.14, -1.02]],
        0.055,
        10,
        X,
        trim("beacon", AMBER),
    );
    wipers(b, &c);
}
