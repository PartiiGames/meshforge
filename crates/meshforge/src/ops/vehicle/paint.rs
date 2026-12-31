//! The vehicle's texture: one atlas for every material. The paintwork is
//! white, so the material's colour is the car's colour; the rest is neutral
//! too and takes its colours from the vertices.

use super::layout::{at, Build, Lay, Rear, Rect, ATLAS};
use super::shell::{lerp, smooth, P2};

/// Half the boot lid's width.
const LID: f32 = 0.60;

const N: usize = ATLAS as usize;

/// An RGB picture being painted, 0..=1, already as shown (sRGB).
pub(super) struct Canvas {
    px: Vec<[f32; 3]>,
}

/// Distance from `p` to the segment `a`-`b`.
fn seg(p: P2, a: P2, b: P2) -> f32 {
    let (d, e) = ([b[0] - a[0], b[1] - a[1]], [p[0] - a[0], p[1] - a[1]]);
    let t = ((d[0] * e[0] + d[1] * e[1]) / (d[0] * d[0] + d[1] * d[1]).max(1e-12)).clamp(0.0, 1.0);
    let q = [e[0] - d[0] * t, e[1] - d[1] * t];
    (q[0] * q[0] + q[1] * q[1]).sqrt()
}

/// Signed distance to a rounded box.
fn rounded(p: P2, c: P2, h: P2, r: f32) -> f32 {
    let q = [(p[0] - c[0]).abs() - h[0] + r, (p[1] - c[1]).abs() - h[1] + r];
    let o = [q[0].max(0.0), q[1].max(0.0)];
    (o[0] * o[0] + o[1] * o[1]).sqrt() + q[0].max(q[1]).min(0.0) - r
}

impl Canvas {
    fn paint(&mut self, r: Rect, f: impl Fn(P2) -> [f32; 3]) {
        for y in r[1] as usize..(r[1] + r[3]) as usize {
            for x in r[0] as usize..(r[0] + r[2]) as usize {
                self.px[y * N + x] = f([x as f32 + 0.5, y as f32 + 0.5]);
            }
        }
    }

    /// Multiplies by `1 - dark * coverage` inside a distance.
    fn shade(&mut self, r: Rect, dark: f32, d: impl Fn(P2) -> f32) {
        for y in r[1] as usize..(r[1] + r[3]) as usize {
            for x in r[0] as usize..(r[0] + r[2]) as usize {
                let a = (0.5 - d([x as f32 + 0.5, y as f32 + 0.5])).clamp(0.0, 1.0) * dark;
                for c in &mut self.px[y * N + x] {
                    *c *= 1.0 - a;
                }
            }
        }
    }

    /// A seam between panels: polyline, pixels.
    fn seam(&mut self, r: Rect, p: &[P2], closed: bool, w: f32) {
        let mut s: Vec<(P2, P2)> = p.windows(2).map(|w| (w[0], w[1])).collect();
        if closed {
            s.push((p[p.len() - 1], p[0]));
        }
        self.shade(r, 0.84, |q| {
            s.iter().fold(f32::MAX, |m, e| m.min(seg(q, e.0, e.1))) - w
        });
    }
}

/// Rounds the corner `b` between `a` and `c` (a parabola).
fn corner(a: P2, b: P2, c: P2) -> [P2; 6] {
    std::array::from_fn(|i| {
        let t = i as f32 / 5.0;
        [0, 1].map(|k| {
            let (u, v) = (lerp(a[k], b[k], t), lerp(b[k], c[k], t));
            lerp(u, v, t)
        })
    })
}

/// A smooth line through points (Catmull-Rom).
fn bend(p: &[P2]) -> Vec<P2> {
    let n = p.len();
    let mut out = vec![p[0]];
    for i in 0..n - 1 {
        let (a, b, c, d) = (p[i.saturating_sub(1)], p[i], p[i + 1], p[(i + 2).min(n - 1)]);
        for k in 1..=6 {
            let t = k as f32 / 6.0;
            out.push([0, 1].map(|j| {
                0.5 * (2.0 * b[j]
                    + (c[j] - a[j]) * t
                    + (2.0 * a[j] - 5.0 * b[j] + 4.0 * c[j] - d[j]) * t * t
                    + (3.0 * b[j] - a[j] - 3.0 * c[j] + d[j]) * t * t * t)
            }));
        }
    }
    out
}

pub(super) fn atlas(l: &Lay) -> Vec<[u8; 4]> {
    let mut c = Canvas {
        px: vec![[1.0; 3]; N * N],
    };
    side(&mut c, l);
    top(&mut c, l);
    // Nose and tail: dark below, the bumper's joint, the boot lid.
    let k = l.end_scale();
    let ends = [(at::FRONT, l.nose()), (at::REAR, -l.nose())];
    for ((r, z), dark) in ends.into_iter().zip(l.s.dark) {
        let line = l.sill(z) + dark;
        c.shade(r, 0.975, |p| (l.front_px([0.0, line, 0.0])[1] - at::FRONT[1]) - (p[1] - r[1]));
    }
    match l.s.rear {
        Rear::Lid => boot(&mut c, l),
        Rear::Gate | Rear::Doors => {
            // A flap over the whole width; two doors meet in the middle.
            let px = |x: f32, y: f32| l.rear_px([x, y, 0.0]);
            let (low, w) = (l.sill(-l.nose()) + l.s.dark[1] + 0.03, 0.74);
            let mut line = vec![px(w, 2.0)];
            line.extend(corner([w, low + 0.06], [w, low], [w - 0.06, low]).map(|p| px(p[0], p[1])));
            line.push(px(0.0, low));
            if l.s.rear == Rear::Doors {
                line.push(px(0.0, 2.0));
            }
            c.seam(at::REAR, &line, false, 0.005 * k);
        }
        Rear::Plain => {}
    }
    // The intake below the grille: only the far version shows it, up close a
    // real one covers it.
    let y = lerp(l.sill(l.nose()), l.shoulder.at(l.nose()), 0.26);
    let m = l.front_px([0.0, y, 0.0]);
    let h = [0.62 * k, 0.026 * k];
    c.shade(at::FRONT, 0.90, |g| rounded(g, m, h, 0.01 * k));
    if bonnet(l) {
        // It ends at the grille: its line meets the headlights.
        let [a, e] = super::tub::bonnet_corner(l);
        c.seam(at::FRONT, &[l.front_px(a), l.front_px(e)], false, 0.005 * k);
    }
    // Headlight: a dark bowl, three lenses, a bright line under them.
    let r = at::HEAD;
    c.paint(r, |p| {
        let q = [(p[0] - r[0]) / r[2], (p[1] - r[1]) / r[3]];
        let mut v = 0.20 + 0.12 * q[1];
        for (i, x) in [0.27, 0.57].into_iter().enumerate() {
            let h = [0.12, 0.25];
            let e = rounded(q, [x, 0.36], h, 0.10) * 60.0;
            let dot = ((q[0] - x) * (q[0] - x) * 5.0 + (q[1] - 0.36) * (q[1] - 0.36)).sqrt();
            let lens = 0.72 + 0.28 * (1.0 - smooth(0.05, 0.2, dot)) - 0.06 * i as f32;
            v += (lens - v) * (0.5 - e).clamp(0.0, 1.0);
        }
        // Along the bottom and up the outer side.
        let strip = rounded(q, [0.5, 0.88], [0.47, 0.065], 0.03)
            .min(rounded(q, [0.93, 0.56], [0.04, 0.38], 0.03))
            * 60.0;
        v += (1.0 - v) * (0.5 - strip).clamp(0.0, 1.0);
        [v, v, (v * 1.03).min(1.0)]
    });
    // Tail light: deep red with a bright frame and a white part.
    let r = at::TAIL;
    c.paint(r, |p| {
        let q = [(p[0] - r[0]) / r[2], (p[1] - r[1]) / r[3]];
        let ring = rounded(q, [0.5, 0.5], [0.42, 0.33], 0.12).abs() - 0.055;
        let hot = (0.5 - ring * 60.0).clamp(0.0, 1.0);
        let rib = 0.85 + 0.15 * smooth(0.1, 0.3, (q[0] * 16.0).fract());
        let mut v = [0.52 * rib, 0.03, 0.03];
        for (a, b) in v.iter_mut().zip([1.0, 0.16, 0.12]) {
            *a += (b - *a) * hot;
        }
        let w = (0.5 - rounded(q, [0.5, 0.62], [0.24, 0.055], 0.03) * 60.0).clamp(0.0, 1.0);
        v.map(|a| a + (0.85 - a) * w)
    });
    let r = at::LENS;
    c.paint(r, |p| {
        let q = [p[0] - r[0] - 0.5 * r[2], p[1] - r[1] - 0.5 * r[3]];
        let d = (q[0] * q[0] + q[1] * q[1]).sqrt() / 13.0;
        let v = 1.0 - 0.72 * smooth(0.62, 0.72, d);
        [v, v, (v * 1.03).min(1.0)]
    });
    let r = at::PLATE;
    c.paint(r, |p| {
        let q = [p[0] - r[0] - 0.5 * r[2], p[1] - r[1] - 0.5 * r[3]];
        let e = rounded(q, [0.0, 0.0], [92.0, 19.0], 4.0).abs() - 1.0;
        let mut v = 0.93 - 0.75 * (0.5 - e).clamp(0.0, 1.0);
        // Blank blocks where a number would be.
        for i in 0..6 {
            let x = -62.0 + 24.0 * i as f32 + if i > 2 { 4.0 } else { 0.0 };
            let d = rounded(q, [x, 0.0], [8.0, 10.0], 2.0);
            v -= 0.68 * (0.5 - d).clamp(0.0, 1.0);
        }
        [v, v, v * 0.97]
    });
    let r = at::VENT;
    c.paint(r, |p| {
        // Slats, round on top, with uprights behind them.
        let k = (p[1] - r[1]) / r[3] * 6.0;
        let f = (k.fract() - 0.5).abs() * 2.0;
        let up = ((p[0] - r[0]) / 14.0).fract() < 0.14;
        let v = 1.0 - smooth(0.45, 0.62, f);
        [(0.22 + if up { 0.2 } else { 0.0 } + 0.78 * v).min(1.0); 3]
    });
    let r = at::DISC;
    c.paint(r, |p| {
        let v = 0.92 + 0.08 * ((p[1] - r[1]) * 0.7).fract();
        [v; 3]
    });
    tyres(&mut c);
    // Glass: dark, a little lighter at the top; seats show as shadows.
    let tint = |v: f32| [0.86 * v, 0.96 * v, 1.08 * v];
    c.paint(at::GLASS, |_| tint(0.22));
    for (k, r) in at::PANES.into_iter().enumerate() {
        c.paint(r, |p| {
            let q = [(p[0] - r[0]) / r[2], (p[1] - r[1]) / r[3]];
            let seat = match k {
                0 | 1 => rounded(q, [0.50, 0.46], [0.15, 0.13], 0.07)
                    .min(rounded(q, [0.50, 0.90], [0.27, 0.32], 0.14)),
                _ => rounded(q, [0.62, 0.42], [0.10, 0.12], 0.06)
                    .min(rounded(q, [0.66, 0.92], [0.15, 0.36], 0.10)),
            };
            let v = 0.27 - 0.08 * q[1];
            let a = 1.0 - smooth(-0.015, 0.015, seat);
            tint(v * (1.0 - 0.5 * a))
        });
    }
    c.px
        .iter()
        .map(|p| {
            let q = p.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
            [q[0], q[1], q[2], 255]
        })
        .collect()
}

/// Whether a bonnet opens in front of the windscreen.
fn bonnet(l: &Lay) -> bool {
    matches!(l.s.build, Build::Car | Build::Sports | Build::Pickup | Build::Van)
}

/// The boot lid, the exhausts' insert and the bumper's dark strip.
fn boot(c: &mut Canvas, l: &Lay) {
    let k = l.end_scale();
    // A dark insert around the exhausts; its ends slope down to the foot.
    let px = |x: f32, y: f32| l.rear_px([x, y, 0.0]);
    let foot = l.sill(-l.nose()) + 0.02;
    let (o, p, q) = (px(0.0, 0.0)[0], px(0.58, foot + 0.150), px(0.74, foot));
    c.shade(at::REAR, 0.975, |g| {
        // Below its top and inside its sloping end.
        let d = [q[0] - p[0], q[1] - p[1]];
        let n = (d[0] * d[0] + d[1] * d[1]).sqrt();
        let end = ((g[0] - p[0]) * d[1] - (g[1] - p[1]) * d[0]) / n;
        (p[1] - g[1]).max(end).max(o - 4.0 - g[0])
    });
    // A slim dark strip across the bumper, with a reflector near each end.
    let y = lerp(l.sill(-l.nose()), l.shoulder.at(-l.nose()), 0.38);
    let (m, h) = (px(0.0, y), [0.75 * k, 0.019 * k]);
    c.shade(at::REAR, 0.96, |g| rounded(g, m, h, 0.015 * k));
    // The boot lid, down to the bumper's ledge.
    let w = LID;
    let y = lerp(l.sill(-l.nose()), l.shoulder.at(-l.nose()), 0.595);
    let mut lid = vec![px(w, 0.95), px(w, y + 0.05)];
    lid.extend(corner([w, y + 0.05], [w, y], [w - 0.05, y]).map(|p| px(p[0], p[1])));
    lid.push(px(0.0, y));
    c.seam(at::REAR, &lid, false, 0.005 * k);
}

fn side(c: &mut Canvas, l: &Lay) {
    let r = at::SIDE;
    let px = |z: f32, y: f32| l.side_px(z, y);
    let s = &l.s;
    let low = s.floor + 0.085;
    let top = |z: f32| l.shoulder.at(z) + 0.02;
    let arch = |w: usize, t: f32| -> P2 {
        // A point on a circle a little outside the arch.
        let (sn, cs) = super::shell::sincos(t);
        let rr = l.arch_r + 0.075;
        [s.axle[w] + sn * rr, l.arch_y + cs * rr]
    };
    for (i, w) in s.doors.windows(2).enumerate() {
        let (a, e) = (w[0], w[1]);
        let last = i + 2 == s.doors.len();
        let bend = 0.075;
        let mut p: Vec<P2> = vec![[a - 0.02, top(a)], [a, s.door_y]];
        p.extend(corner([a, low + bend], [a, low], [a - bend, low]));
        // The last door's rear edge follows the arch.
        let rear = s.axle[1] + l.arch_r + 0.075;
        if last && e < rear {
            let q = [rear + 0.012, low];
            p.extend(corner([q[0] + bend, low], q, [q[0] - 0.012, low + 0.6 * bend]));
            for k in 0..=6 {
                let q = arch(1, 1.62 - 0.2 * k as f32);
                if q[0] > e && q[1] > low + 0.6 * bend {
                    p.push(q);
                }
            }
        } else {
            p.extend(corner([e + bend, low], [e, low], [e, low + bend]));
            p.push([e, s.door_y]);
        }
        p.push([e - 0.02, top(e)]);
        let q: Vec<P2> = p.iter().map(|p| px(p[0], p[1])).collect();
        c.seam(r, &q, false, 0.75);
    }
    for &[z0, z1, y0, y1] in &s.hatches {
        let (p, q) = (px(z1, y1), px(z0, y0));
        let m = [0.5 * (p[0] + q[0]), 0.5 * (p[1] + q[1])];
        let h = [0.5 * (q[0] - p[0]), 0.5 * (q[1] - p[1])];
        c.shade(r, 0.84, |g| rounded(g, m, h, 5.0).abs() - 0.75);
    }
    // Bumper joints and the fuel flap.
    let f = s.axle[0] + l.arch_r;
    let b = s.axle[1] - l.arch_r;
    if matches!(s.build, Build::Car | Build::Sports) {
        // As high as the doors' edges are.
        let d = s.door_y - 0.62;
        let q = [px(f + 0.01, 0.52 + d), px(f + 0.16, 0.56 + d), px(f + 0.24, 0.62 + d)];
        c.seam(r, &bend(&q), false, 0.7);
        let q = [px(b - 0.01, 0.52 + d), px(b - 0.18, 0.56 + d), px(b - 0.30, 0.66 + d)];
        c.seam(r, &bend(&q), false, 0.7);
        let (m, k) = (px(b + 0.10, 0.775 + d), l.scale());
        let flap = |p| rounded(p, m, [0.075 * k, 0.062 * k], 0.02 * k).abs() - 0.7;
        c.shade(r, 0.84, flap);
    }
    // The dark foot of the body.
    c.shade(r, 0.975, |p| {
        let z = l.side_z(p[0]);
        // The bumpers reach round to the wheels.
        let dark = if z > f {
            s.dark[0]
        } else if z < b {
            s.dark[1]
        } else {
            s.dark[2]
        };
        px(z, l.sill(z) + dark)[1] - p[1]
    });
}

fn top(c: &mut Canvas, l: &Lay) {
    let r = at::TOP;
    let s = &l.s;
    let px = |x: f32, z: f32| l.top_px(x, z);
    if !bonnet(l) {
        return;
    }
    // Bonnet: a line along the wings to the inner end of the headlight;
    // boot lid.
    let nose = l.nose();
    let w = s.belt_half - 0.02;
    let end = super::tub::bonnet_corner(l)[0];
    let q = [
        px(w + 0.01, s.belt_z[1] - 0.25),
        px(w - 0.01, s.axle[0] - 0.05),
        px(lerp(w, end[0], 0.40), end[2] - 0.30),
        px(end[0], end[2]),
    ];
    c.seam(r, &bend(&q), false, 0.75);
    if s.rear != Rear::Lid {
        return;
    }
    let q = [
        px(LID + 0.02, s.belt_z[0] + 0.25),
        px(LID, 0.05 - nose),
    ];
    c.seam(r, &q, false, 0.75);
}

fn tyres(c: &mut Canvas) {
    let r = at::TREAD;
    c.paint(r, |p| {
        let (u, v) = (p[0], (p[1] - r[1]) / r[3]);
        // Two long grooves, and slanted cuts that mirror about the middle.
        let m = (v - 0.5).abs();
        let groove = (m - 0.13).abs() < 0.022;
        let t = ((u + m * 60.0) / 16.0).fract();
        let cut = t < 0.24 && m > 0.15;
        let mid = m < 0.10 && ((u + 6.0) / 32.0).fract() < 0.12;
        let g = if groove || cut || mid { 0.35 } else { 1.0 };
        [g; 3]
    });
    let r = at::WALL;
    c.paint(r, |p| {
        let v = (p[1] - r[1]) / r[3];
        let ring = |a: f32| 1.0 - smooth(0.0, 0.035, (v - a).abs());
        let shoulder = v < 0.22 && (p[0] / 16.0).fract() < 0.24;
        let g = 0.86 + 0.5 * ring(0.36) + 0.4 * ring(0.86) - if shoulder { 0.45 } else { 0.0 };
        [g.min(1.0); 3]
    });
}
