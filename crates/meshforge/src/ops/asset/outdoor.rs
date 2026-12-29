//! Fence, lamp post, staircase and bridge.

use super::build::sincos;
use super::containers::{METAL, WOOD_DARK};
use super::furniture::WOOD;
use super::{err, size_of, AssetKind, AssetMaterial, AssetParams, Builder, DEF_SEGMENTS};
use crate::ops::ShapeError;

pub(crate) const LAMP_LIGHT: AssetMaterial = AssetMaterial {
    name: "lamp_light",
    color: [0.6, 0.42, 0.2, 1.0],
    metallic: 0.0,
    roughness: 0.3,
    emissive: Some([0.9, 0.5, 0.16]),
};

/// `k` centres evenly spread over `[a, b]`.
fn spread(a: f32, b: f32, k: u32) -> impl Iterator<Item = f32> {
    (0..k).map(move |i| a + (b - a) * (i as f32 + 0.5) / k as f32)
}

/// Fence along x: `panels + 1` posts, two rails per panel (each runs into
/// both posts, no two touch) and `pickets` boards per panel. Tags:
/// `posts`, `rails`, `pickets`.
pub(crate) fn fence(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let [w, h, d] = size_of(AssetKind::Fence, p);
    let n = p.panels.unwrap_or(3);
    if !(1..=32).contains(&n) {
        return Err(err(
            "panels",
            format!("must be 1..=32, got {n}"),
            "int, 1 <= panels <= 32",
            "about one panel per 1-2 m of fence; place several fences for a long run",
        ));
    }
    let k = p.pickets.unwrap_or(4);
    if k > 16 {
        return Err(err(
            "pickets",
            format!("must be 0..=16, got {k}"),
            "int, 0 <= pickets <= 16 (per panel; 0: rails only)",
            "4 is typical",
        ));
    }
    let (hx, hz) = (0.5 * w, 0.5 * d);
    // Post width along x: the depth, or less so posts never overlap.
    let pw = d.min(0.4 * w / (n + 1) as f32).min(0.15 * h);
    let pitch = (w - pw) / n as f32;
    // Offsets below this would round together (the parts would share
    // vertices once welded by position).
    let feature = 1e-5 * w.max(h).max(d);
    if 0.2 * pw < feature {
        return Err(err(
            "panels",
            format!("{n} panels are too many for a {w} m fence {h} m high"),
            "fewer panels, or a longer or taller fence",
            "lower \"panels\" (about one per 1-2 m)",
        ));
    }
    let xs: Vec<f32> = (0..=n).map(|i| -hx + 0.5 * pw + i as f32 * pitch).collect();
    // A long run keeps its boards sharp: they are small on it, and chamfers
    // would cost about 20 (10 + k) triangles a panel, past a prop's 5,000.
    if n * (10 + k) > 240 {
        b.bevel = 0.0;
    }
    b.part(&["posts"], WOOD_DARK);
    // The far version: pointed boards for a short run, else flat ones, and
    // fewer and wider ones when even those cost more than a quarter.
    let quarter = (108 * (n + 1) + n * if b.bevel > 0.0 { 88 } else { 24 } + 20 * n * k) / 4;
    let quarter = quarter.max(300);
    let pointed = 20 * (n + 1) + 24 + 16 * n * k <= quarter;
    let k = if b.far {
        let room = quarter.saturating_sub(12 * (n + 1) + 24) / (12 * n);
        k.min(room.max(1))
    } else {
        k
    };
    // Posts with a pointed cap over a neck.
    let cap = (0.7 * pw).min(0.12 * h);
    for &x in &xs {
        let at = |y: f32, k: f32| ([x, y, 0.0], [0.5 * k * pw, k * hz]);
        if b.far {
            let mut post = vec![at(0.0, 1.0), at(h - 0.6 * cap, 1.0), at(h, 0.12)];
            if !pointed {
                post = vec![at(0.0, 1.0), at(h, 1.0)];
            }
            b.post(&post);
            continue;
        }
        b.post(&[
            at(0.0, 0.92),
            at(h - 1.5 * cap, 0.92),
            at(h - 1.35 * cap, 0.74),
            at(h - 1.1 * cap, 0.74),
            at(h - 0.95 * cap, 1.0),
            at(h - 0.7 * cap, 1.0),
            at(h, 0.12),
        ]);
    }
    let rh = (0.08 * h).min(0.5 * pitch).max(1e-3);
    let rz = 0.16 * d;
    b.part(&["rails"], WOOD);
    // (Far: one right through the posts.)
    let runs = if b.far { 1 } else { n as usize };
    for i in 0..runs {
        let to = if b.far { xs[n as usize] } else { xs[i + 1] };
        let (x0, x1) = (xs[i] + 0.2 * pw, to - 0.2 * pw);
        for yc in [0.3 * h, 0.75 * h] {
            b.cuboid([x0, yc - 0.5 * rh, -rz], [x1, yc + 0.5 * rh, rz]);
        }
    }
    if k > 0 {
        b.part(&["pickets"], WOOD);
        let gap = pitch - pw;
        let half = 0.3 * gap / k as f32;
        if half < feature {
            return Err(err(
                "pickets",
                format!("{k} pickets per panel do not fit {n} panels in {w} m"),
                "fewer pickets or panels, or a longer fence",
                "lower \"pickets\" or \"panels\"",
            ));
        }
        let pz = 0.15 * d;
        for i in 0..n as usize {
            for x in spread(xs[i] + 0.5 * pw, xs[i + 1] - 0.5 * pw, k) {
                // Pointed boards, not all the same height.
                let j = (b.face_mark() % 7) as f32 / 7.0;
                let (y0, y1) = ((0.07 + 0.015 * j) * h, (0.9 + 0.025 * j) * h);
                let tip = (0.9 * half).min(0.1 * h);
                let (zo, c) = (1.75 * pz, 0.35 * half);
                let f0 = b.face_mark();
                if b.far {
                    let mut board = vec![[x - half, y0], [x + half, y0]];
                    if pointed {
                        board.extend([[x + half, y1 - tip], [x, y1], [x - half, y1 - tip]]);
                    } else {
                        let y1 = y1 - 0.4 * tip;
                        board.extend([[x + half, y1], [x - half, y1]]);
                    }
                    b.prism_z(&board, None, 0.7 * pz, zo);
                    b.grain_uvs(f0, [0.0, 1.0, 0.0], b.last_shift());
                    continue;
                }
                b.prism_z(
                    &[
                        [x - half, y0],
                        [x + half, y0],
                        [x + half, y1 - tip],
                        [x + c, y1],
                        [x - c, y1],
                        [x - half, y1 - tip],
                    ],
                    None,
                    0.7 * pz,
                    zo,
                );
                b.grain_uvs(f0, [0.0, 1.0, 0.0], b.last_shift());
            }
        }
    }
    Ok(())
}

/// Street lamp: a stepped base, a pole, a glowing lantern (emissive
/// `lamp_light` material) and a conical cap reaching the top. Tags:
/// `base`, `pole`, `lamp`, `lamp_cap`.
pub(crate) fn lamp_post(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let [w, h, d] = size_of(AssetKind::LampPost, p);
    let seg = p.segments.unwrap_or(DEF_SEGMENTS);
    // Unit radius: the base fills the size across.
    let (sx, sz) = (0.5 * w, 0.5 * d);
    let turned = |b: &mut Builder, prof: &[[f32; 2]], seg: u32| {
        let p: Vec<[f32; 2]> = prof.iter().map(|q| [q[0], q[1] * h]).collect();
        b.lathe(&p, seg, false, 0.0, 0.0, sx, sz);
    };
    let far = b.far;
    b.part(&["base"], METAL);
    if far {
        let base = [
            [1.0, 0.0],
            [1.0, 0.022],
            [0.7, 0.05],
            [0.42, 0.09],
            [0.3, 0.145],
        ];
        turned(b, &base, if seg < 32 { seg.min(8) } else { 12 });
        b.part(&["pole"], METAL);
        let pole = [
            [0.24, 0.14],
            [0.2, 0.2],
            [0.14, 0.63],
            [0.14, 0.735],
            [0.48, 0.782],
            [0.48, 0.79],
        ];
        turned(b, &pole, 6);
    }
    let near = |b: &mut Builder, prof: &[[f32; 2]], seg: u32| {
        if !far {
            turned(b, prof, seg);
        }
    };
    near(
        b,
        &[
            [1.0, 0.0],
            [1.0, 0.018],
            [0.9, 0.026],
            [0.78, 0.028],
            [0.72, 0.05],
            [0.5, 0.075],
            [0.42, 0.09],
            [0.4, 0.13],
            [0.3, 0.145],
        ],
        seg,
    );
    b.part(&["pole"], METAL);
    // Slim, with collars; it swells into the cup under the lantern.
    near(
        b,
        &[
            [0.24, 0.14],
            [0.24, 0.17],
            [0.33, 0.178],
            [0.33, 0.188],
            [0.2, 0.198],
            [0.15, 0.6],
            [0.25, 0.608],
            [0.25, 0.62],
            [0.14, 0.63],
            [0.13, 0.735],
            [0.27, 0.745],
            [0.33, 0.765],
            [0.5, 0.782],
            [0.5, 0.79],
        ],
        (seg / 2).max(6),
    );
    // A six-sided lantern: panes leaning out, bars on their edges.
    // The flat look has no shading to show its shape: a brighter colour.
    let light = if b.textured {
        LAMP_LIGHT
    } else {
        AssetMaterial {
            color: [1.0, 0.85, 0.55, 1.0],
            emissive: Some([1.0, 0.75, 0.4]),
            ..LAMP_LIGHT
        }
    };
    b.part(&["lamp"], light);
    turned(b, &[[0.4, 0.786], [0.6, 0.905]], 6);
    b.part(&["lamp"], METAL);
    let k = 0.045 * sx.min(sz);
    for i in 0..6 {
        let (s, c) = sincos(std::f32::consts::TAU * i as f32 / 6.0);
        let at = |r: f32, y: f32| [r * s * sx, y * h, r * c * sz];
        b.beam(at(0.41, 0.785), at(0.62, 0.908), [c, 0.0, -s], k, k);
    }
    b.part(&["lamp_cap"], METAL);
    if far {
        turned(
            b,
            &[[0.74, 0.903], [0.74, 0.912], [0.24, 0.962], [0.08, 0.974]],
            6,
        );
        turned(b, &[[0.05, 0.97], [0.11, 0.985], [0.02, 1.0]], 4);
    }
    near(
        b,
        &[
            [0.74, 0.903],
            [0.74, 0.912],
            [0.42, 0.945],
            [0.24, 0.958],
            [0.24, 0.966],
            [0.08, 0.974],
        ],
        6,
    );
    near(
        b,
        &[
            [0.05, 0.97],
            [0.1, 0.98],
            [0.11, 0.986],
            [0.07, 0.995],
            [0.02, 1.0],
        ],
        8,
    );
    Ok(())
}

/// A staircase's `steps` up to the height `top`.
pub(super) fn steps_of(p: &AssetParams, top: f32) -> Result<u32, ShapeError> {
    Ok(match p.steps {
        Some(n) if !(2..=64).contains(&n) => {
            return Err(err(
                "steps",
                format!("must be 2..=64, got {n}"),
                "int, 2 <= steps <= 64",
                "drop \"steps\": the default makes each step about 18 cm high",
            ))
        }
        Some(n) => n,
        None => ((top / 0.18).round() as u32).clamp(2, 64),
    })
}

/// A bridge's `arch`.
pub(super) fn arch_of(p: &AssetParams) -> Result<f32, ShapeError> {
    let arch = p.arch.unwrap_or(0.4);
    if !(arch.is_finite() && (0.0..=0.8).contains(&arch)) {
        return Err(err(
            "arch",
            format!("must be 0..=0.8, got {arch}"),
            "number, 0 <= arch <= 0.8 (the deck's rise to the middle, as a share of its height)",
            "0 for a flat bridge, 0.4 (the default) for a gentle arch",
        ));
    }
    Ok(arch)
}

/// Staircase rising towards -Z (its first step at the front, +Z):
/// `steps` treads between two closed side stringers, and with `rails` a
/// post at each end of both stringers and a sloped handrail between their
/// tops. With rails the size's height includes them (0.9 m, at most 30%
/// of the height). Tags: `treads`, `stringers`, `posts`, `handrails`.
pub(crate) fn staircase(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let [w, h, d] = size_of(AssetKind::Staircase, p);
    let rails = p.rails.unwrap_or(true);
    let rail_h = if rails { (0.3 * h).min(0.9) } else { 0.0 };
    let top = h - rail_h;
    let n = steps_of(p, top)?;
    let (hx, hz) = (0.5 * w, 0.5 * d);
    let (rise, run) = (top / n as f32, d / n as f32);
    let tt = 0.3 * rise;
    let st = (0.08 * w).min(0.6 * run).max(1e-3);
    b.part(&["treads"], WOOD);
    for i in 0..n {
        let y1 = (i + 1) as f32 * rise;
        // The first tread's front and the last one's back stay a hair
        // inside the stringers' end faces (no coplanar faces).
        let z0 = if i + 1 == n {
            -hz + 0.02 * run
        } else {
            hz - (i + 1) as f32 * run
        };
        let z1 = if i == 0 {
            hz - 0.02 * run
        } else {
            hz - i as f32 * run
        };
        let (xa, xb) = (-hx + 0.5 * st, hx - 0.5 * st);
        if b.far && i + 1 < n {
            // A wedge: its underside rises to the back. Not the last one:
            // its back shows.
            let at = |x: f32| vec![[x, y1, z0], [x, y1, z1], [x, y1 - tt, z1]];
            b.loft(&[at(xa), at(xb)]);
            continue;
        }
        b.cuboid([xa, y1 - tt, z0], [xb, y1, z1]);
    }
    // Side stringers: a band along the slope above the tread noses,
    // clipped by the ground, the front, the back and just under the top.
    let k = rise / run;
    let m = 0.3 * rise;
    let depth = 2.8 * rise;
    let yc = top - 0.5 * tt;
    let prof = [
        [hz, 0.0],
        [hz, rise + m],
        [hz - (yc - rise - m) / k, yc],
        [-hz, yc],
        [-hz, top + rise + m - depth],
        [hz - (depth - rise - m) / k, 0.0],
    ];
    b.part(&["stringers"], WOOD_DARK);
    for (x0, x1) in [(-hx, -hx + st), (hx - st, hx)] {
        let f0 = b.face_mark();
        b.prism_x(&prof, None, x0, x1);
        b.grain_uvs(f0, super::build::norm([0.0, k, -1.0]), b.last_shift());
    }
    if rails {
        let pw = 0.8 * st;
        let (zb, zt) = (hz - 0.55 * pw - 0.05 * pw, -hz + 0.55 * pw + 0.05 * pw);
        let (tb, tp) = (rise + rail_h, h);
        // The rail stays well under the post tops and inside the posts.
        let rt = (0.3 * pw).min(0.15 * rail_h).min(0.3 * rise);
        for xc in [-hx + 0.5 * st, hx - 0.5 * st] {
            b.part(&["posts"], WOOD_DARK);
            // Just above the ground: the stringer stands on it.
            b.cuboid(
                [xc - 0.5 * pw, 0.05 * rise, zb - 0.5 * pw],
                [xc + 0.5 * pw, tb, zb + 0.5 * pw],
            );
            b.cuboid(
                [xc - 0.5 * pw, top - rise, zt - 0.5 * pw],
                [xc + 0.5 * pw, tp, zt + 0.5 * pw],
            );
            // Balusters between them, on every other tread.
            for i in (1..n.saturating_sub(1)).step_by(if n > 24 { 4 } else { 2 }) {
                let z = hz - (i as f32 + 0.5) * run;
                let u = (z - zb) / (zt - zb);
                let y0 = (i + 1) as f32 * rise - 0.5 * tt;
                let bw = 0.26 * pw;
                let y1 = tb - rt + (tp - tb) * u;
                if b.far {
                    // Three-sided.
                    let r = 1.2 * bw;
                    let at = |y: f32| vec![[xc - r, y, z + r], [xc + r, y, z + r], [xc, y, z - r]];
                    b.loft(&[at(y0), at(y1)]);
                    continue;
                }
                b.post(&[([xc, y0, z], [bw, bw]), ([xc, y1, z], [bw, bw])]);
            }
            b.part(&["handrails"], WOOD_DARK);
            b.beam(
                [xc, tb - rt, zb],
                [xc, tp - rt, zt],
                [0.0, 1.0, 0.0],
                rt,
                0.35 * pw,
            );
        }
    }
    Ok(())
}

/// Footbridge along x: planks across the deck following a parabolic arch,
/// two beams under it (segments between posts), legs at the four corners
/// and, with `rails`, posts on both sides with handrails between their
/// tops. Tags: `planks`, `beams`, `posts`, `handrails`.
pub(crate) fn bridge(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let [w, h, d] = size_of(AssetKind::Bridge, p);
    let rails = p.rails.unwrap_or(true);
    let arch = arch_of(p)?;
    let (hx, hz) = (0.5 * w, 0.5 * d);
    let rail_h = if rails { (0.45 * h).min(0.9) } else { 0.0 };
    let deck = h - rail_h; // deck top in the middle
    let y_end = (1.0 - arch) * deck; // deck top at the ends
    let curve = |x: f32| {
        let u = x / hx;
        y_end + (deck - y_end) * (1.0 - u * u)
    };
    let slope = |x: f32| -2.0 * (deck - y_end) * x / (hx * hx);
    // Post intervals: even, so a post stands in the middle.
    let ni = (2 * ((w / 1.9).round() as u32).max(1)).min(10);
    let pw = (0.1 * d).min(0.12 * deck).min(0.2 * w / ni as f32);
    // Planks and beams no thicker than a post, so tilted ones stay
    // inside the size (and the end posts).
    let tt = (0.04 * deck).min(0.06).min(pw);
    let bh = (0.08 * deck).min(0.15).min(pw);
    let x_post = |j: u32| -(hx - 0.5 * pw) + j as f32 * (w - pw) / ni as f32;
    let z_post = hz - 0.5 * pw;
    // Planks: an odd count, so one is centred (its top is the deck's).
    let np = (2 * ((w / 0.5).round() as u32) + 1).clamp(3, 41);
    let inner = w - 2.0 * pw;
    let s = inner / np as f32;
    b.part(&["planks"], WOOD);
    for i in 0..np {
        let x = -hx + pw + (i as f32 + 0.5) * s;
        let g = slope(x);
        let l = (1.0 + g * g).sqrt();
        let (t, nrm) = ([1.0 / l, g / l, 0.0], [-g / l, 1.0 / l, 0.0]);
        let y = curve(x);
        let c = [x - 0.5 * tt * nrm[0], y - 0.5 * tt * nrm[1], 0.0];
        b.obox(c, [t, nrm, [0.0, 0.0, 1.0]], [0.425 * s, 0.5 * tt, z_post]);
    }
    // Beams under the posts' line, one curved piece a side: bent at every
    // plank's middle, where their top reaches a little into the plank.
    b.part(&["beams"], WOOD_DARK);
    let mut xs = vec![x_post(0)];
    if b.far && arch > 0.0 {
        // Few bends, but no gap under the planks.
        let least: u32 = if arch > 0.5 { 6 } else { 4 };
        let m = ni * least.div_ceil(ni);
        xs.extend((1..m).map(|i| x_post(0) + i as f32 * (w - pw) / m as f32));
    } else if arch > 0.0 {
        xs.extend((0..np).map(|i| -hx + pw + (i as f32 + 0.5) * s));
    }
    xs.push(x_post(ni));
    for z in [-z_post, z_post] {
        if b.far {
            // Three-sided, its flat top up in the planks.
            let secs: Vec<Vec<[f32; 3]>> = xs
                .iter()
                .map(|&x| {
                    let (y, hw) = (curve(x) - 0.2 * tt, 0.4 * pw);
                    vec![[x, y, z - hw], [x, y, z + hw], [x, y - bh, z]]
                })
                .collect();
            b.loft(&secs);
            continue;
        }
        let top = |x: f32| curve(x) - 0.7 * tt;
        let pts: Vec<[f32; 3]> = xs
            .iter()
            .flat_map(|&x| {
                let (y, hw) = (top(x), 0.3 * pw);
                [
                    [x, y, z - hw],
                    [x, y, z + hw],
                    [x, y - bh, z + hw],
                    [x, y - bh, z - hw],
                ]
            })
            .collect();
        let end = 4 * (xs.len() as u32 - 1);
        let mut faces = vec![[3, 2, 1, 0], [end, end + 1, end + 2, end + 3]];
        for i in (0..end).step_by(4) {
            for k in 0..4 {
                let l = (k + 1) % 4;
                faces.push([i + k, i + l, i + 4 + l, i + 4 + k]);
            }
        }
        let faces: Vec<&[u32]> = faces.iter().map(|f| &f[..]).collect();
        b.solid(&pts, &faces);
    }
    // The end posts reach the beams, however low the rails are for the size.
    let end_top = (y_end + rail_h).max(curve(x_post(0)) - tt);
    b.part(&["posts"], WOOD_DARK);
    for z in [-z_post, z_post] {
        for j in 0..=ni {
            let x = x_post(j);
            let end = j == 0 || j == ni;
            if !end && !rails {
                continue;
            }
            let y0 = if end { 0.0 } else { curve(x) - tt - bh };
            let y1 = if end { end_top } else { curve(x) + rail_h };
            b.cuboid(
                [x - 0.5 * pw, y0, z - 0.5 * pw],
                [x + 0.5 * pw, y1, z + 0.5 * pw],
            );
        }
    }
    if rails {
        b.part(&["handrails"], WOOD_DARK);
        // Each segment ends a quarter post from the post's centre and its
        // corners lean at most 0.2 post widths further: two segments
        // meeting at a post keep apart, and inside it.
        let rt = 0.2 * pw;
        // Post tops (at the ends curve(x) is a little higher than y_end).
        let top = |j: u32| {
            if j == 0 || j == ni {
                end_top
            } else {
                curve(x_post(j)) + rail_h
            }
        };
        for z in [-z_post, z_post] {
            if b.far {
                // One bent rail through the posts.
                let ends = [0, ni].map(|j| x_post(j) + if j == 0 { 0.25 } else { -0.25 } * pw);
                let bends = (1..ni).filter(|_| arch > 0.0).map(x_post);
                let xs: Vec<f32> = [ends[0]]
                    .into_iter()
                    .chain(bends)
                    .chain([ends[1]])
                    .collect();
                let secs: Vec<Vec<[f32; 3]>> = xs
                    .iter()
                    .enumerate()
                    .map(|(i, &x)| {
                        let end = i == 0 || i + 1 == xs.len();
                        let y = if end { end_top } else { curve(x) + rail_h } - rt;
                        [[1.0, -1.0], [-1.0, -1.0], [-1.0, 1.0], [1.0, 1.0f32]]
                            .iter()
                            .map(|q| [x, y + 0.9 * rt * q[1], z + rt * q[0]])
                            .collect()
                    })
                    .collect();
                b.loft(&secs);
                continue;
            }
            for j in 0..ni {
                let (xa, xb) = (x_post(j) + 0.25 * pw, x_post(j + 1) - 0.25 * pw);
                // Heights on the line between the two post tops.
                let (ya, yb) = (top(j) - rt, top(j + 1) - rt);
                let f = |x: f32| {
                    let t = (x - x_post(j)) / (x_post(j + 1) - x_post(j));
                    ya + (yb - ya) * t
                };
                b.beam([xa, f(xa), z], [xb, f(xb), z], [0.0, 1.0, 0.0], rt, rt);
            }
        }
    }
    Ok(())
}
