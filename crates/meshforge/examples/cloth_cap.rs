//! A six-panel cap on a head form: a cloth crown sewn to a rigid bill.
//!
//! The crown (six panels, a button on top) is cloth; the bill is a rigid
//! slab that is also a collider. The crown's band in front (±65° about the
//! front) is pinned and bound to the bill (`ClothSim::bind_pins`), so it
//! follows the bill exactly; the rest of the band rests on the head form (a
//! sphere, radius 0.10 m). Head and bill move together: a settle, a slow
//! head turn (±40°) and a nod (25° down, 15° up). `--structured` stiffens the
//! two front panels (`ClothOptions::bend_scale`, `stretch_scale`), as a
//! buckram backing does; without it the whole crown is one soft twill.
//!
//! ```sh
//! cargo run --release --example cloth_cap [--features rayon] -- [--res P] [--substeps S]
//!     [--structured] [--still] [--frames N] [--bend B] [--front-bend X] [--front-stretch X] [--out DIR]
//! ```
//!
//! `--res P`: P segments per panel around (6P around the band; 18 = 2.2k
//! vertices, 28 = 5.1k, 40 = 10.6k). Prints the time per frame (all
//! frames, and the moving part); `--out` also writes `scene.json`,
//! `frames.bin` (cloth, frames 0..=N, f32 LE) and `head.bin` / `bill.bin`
//! (the colliders' vertices per frame). Builds for wasm32-wasip1 too.

use meshforge::math::Point3;
use meshforge::ops::cloth::{ClothCollider, ClothOptions, ClothSim};
use meshforge::Mesh;
use std::f32::consts::PI;
use std::fmt::Write as _;
use std::time::Instant;

const HEAD_R: f32 = 0.10;
const BAND_R: f32 = 0.096;
const CROWN_H: f32 = 0.085;
/// The band is pinned to the bill over ±PIN_HALF_DEG about the front, the
/// bill's own span.
const PIN_HALF_DEG: f32 = 65.0;
const BILL_HALF_DEG: f32 = 65.0;
/// The bill as a collider starts this far out from the band (the rendered
/// bill reaches the band): a thin collider within the contact reach (2 x
/// thickness) of free cloth vertices threw them by a centimetre or more
/// near its end walls (6 mm off the band: still), so its collision shape
/// stays clear of the crown, which hangs above and behind it anyway. Pins
/// are bound across the gap and follow it rigidly.
const BILL_GAP: f32 = 0.012;

struct Cap {
    v: Vec<Point3>,
    f: Vec<Vec<u32>>,
    /// Per face: 0 back panel, 1 front panel, 2 seam, 3 button.
    look: Vec<u8>,
    front_v: Vec<bool>,
    band_front: Vec<u32>,
}

fn cap(p: usize, zb: f32) -> Cap {
    let n0 = 6 * p;
    let nr = (p as f32 * 1.4).round() as usize;
    // Rings from the band (θ = 90°) to the top; halve the count where the
    // ring's edges get short (no slivers at the top). The six seams stay
    // on grid lines while the count is a multiple of 6; above that is the
    // button.
    let ds = (PI / 2.0) * (BAND_R + CROWN_H) / 2.0 / nr as f32;
    let mut rings: Vec<(f32, f32, usize)> = Vec::new();
    let mut n = n0;
    for i in 0..nr {
        let th = (PI / 2.0) * (1.0 - i as f32 / nr as f32);
        let r = BAND_R * th.sin();
        if (2.0 * PI * r / n as f32) < 0.5 * ds && n % 2 == 0 && n > 6 {
            n /= 2;
        }
        rings.push((r, zb + CROWN_H * th.cos(), n));
    }
    let mut v = Vec::new();
    let mut start = Vec::new();
    for &(r, z, n) in &rings {
        start.push(v.len() as u32);
        for j in 0..n {
            let a = 2.0 * PI * j as f32 / n as f32;
            v.push([r * a.cos(), r * a.sin(), z]);
        }
    }
    let top = v.len() as u32;
    v.push([0.0, 0.0, zb + CROWN_H]);
    let mut f: Vec<Vec<u32>> = Vec::new();
    let mut look = Vec::new();
    // Column `j` of `n` (between vertices j and j+1): panel and seam.
    let kind = |j: usize, n: usize, ring: usize| -> u8 {
        if ring + 2 >= rings.len() || n % 6 != 0 {
            return 3;
        }
        let per = n / 6;
        let panel = j / per;
        let jj = j % per;
        if jj == 0 || jj + 1 == per {
            2
        } else if panel == 0 || panel == 5 {
            1
        } else {
            0
        }
    };
    for k in 0..rings.len() - 1 {
        let (n0, n1) = (rings[k].2, rings[k + 1].2);
        let o = |j: usize| start[k] + (j % n0) as u32;
        let i = |j: usize| start[k + 1] + (j % n1) as u32;
        if n0 == n1 {
            for j in 0..n0 {
                f.push(vec![o(j), o(j + 1), i(j + 1), i(j)]);
                look.push(kind(j, n0, k));
            }
        } else {
            for j in 0..n1 {
                let kd = kind(j, n1, k);
                f.push(vec![o(2 * j), o(2 * j + 1), i(j)]);
                f.push(vec![o(2 * j + 1), o(2 * j + 2), i(j + 1)]);
                f.push(vec![o(2 * j + 1), i(j + 1), i(j)]);
                look.extend([kd, kd, kd]);
            }
        }
    }
    let k = rings.len() - 1;
    let nl = rings[k].2;
    for j in 0..nl {
        f.push(vec![
            start[k] + j as u32,
            start[k] + ((j + 1) % nl) as u32,
            top,
        ]);
        look.push(3);
    }
    // Front panels' vertices: azimuth within 60° of the front (+X). The
    // crown's top vertex (on the axis, no azimuth) belongs to no panel and
    // stays soft.
    let front_v = v
        .iter()
        .map(|q| q[0].hypot(q[1]) > 1e-6 && q[1].atan2(q[0]).abs() <= PI / 3.0 + 1e-4)
        .collect();
    let band_front = (0..n0 as u32)
        .filter(|&j| {
            let a = 2.0 * PI * j as f32 / n0 as f32;
            let a = if a > PI { a - 2.0 * PI } else { a };
            a.abs() <= PIN_HALF_DEG.to_radians() + 1e-4
        })
        .map(|j| start[0] + j)
        .collect();
    Cap {
        v,
        f,
        look,
        front_v,
        band_front,
    }
}

/// The bill: a closed slab 3 mm thick, its inner edge on the band circle
/// (±65° about the front), from `start` out from the band (0 for the
/// rendered bill), its top 2 mm below the band, reaching 7.5 cm forward, pitched down 10° and
/// curved down at the sides.
fn bill(zb: f32, start: f32) -> Mesh {
    let (na, nr, len) = (40usize, 8usize, 0.075f32);
    let half = BILL_HALF_DEG.to_radians();
    let mut v: Vec<Point3> = Vec::new();
    for layer in 0..2 {
        for i in 0..=nr {
            for j in 0..=na {
                let a = -half + 2.0 * half * j as f32 / na as f32;
                let u = i as f32 / nr as f32;
                let reach = len * (a / half * PI / 2.0).cos().max(0.0).powf(0.6);
                let reach = reach.max(start + 0.004);
                let r = BAND_R + 0.001 + start + u * (reach - start);
                let s = (a / half).powi(2);
                let t = (r - BAND_R) / len;
                let z = zb - 0.002 - 0.176 * (r - BAND_R) - 0.012 * s * t - 0.003 * layer as f32;
                v.push([r * a.cos(), r * a.sin(), z]);
            }
        }
    }
    let w = na + 1;
    let id = |l: usize, i: usize, j: usize| (l * (nr + 1) * w + i * w + j) as u32;
    let mut f: Vec<Vec<u32>> = Vec::new();
    for i in 0..nr {
        for j in 0..na {
            f.push(vec![
                id(0, i, j),
                id(0, i + 1, j),
                id(0, i + 1, j + 1),
                id(0, i, j + 1),
            ]);
            f.push(vec![
                id(1, i, j),
                id(1, i, j + 1),
                id(1, i + 1, j + 1),
                id(1, i + 1, j),
            ]);
        }
    }
    // Side walls around the rim: inner edge (i = 0), outer edge (i = nr),
    // and the two ends (j = 0, j = na).
    for j in 0..na {
        f.push(vec![
            id(0, 0, j),
            id(0, 0, j + 1),
            id(1, 0, j + 1),
            id(1, 0, j),
        ]);
        f.push(vec![
            id(0, nr, j + 1),
            id(0, nr, j),
            id(1, nr, j),
            id(1, nr, j + 1),
        ]);
    }
    for i in 0..nr {
        f.push(vec![
            id(0, i + 1, 0),
            id(0, i, 0),
            id(1, i, 0),
            id(1, i + 1, 0),
        ]);
        f.push(vec![
            id(0, i, na),
            id(0, i + 1, na),
            id(1, i + 1, na),
            id(1, i, na),
        ]);
    }
    Mesh::from_polygons(&v, &f).expect("bill mesh")
}

fn head() -> Mesh {
    let mut m = Mesh::uv_sphere(HEAD_R, 64, 32);
    for p in m.positions_mut() {
        *p = [p[0], -p[2], p[1]];
    }
    m
}

fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Head pose at frame `f`: (yaw about Z through the head's centre, nod
/// about Y through the neck at z = -0.1), radians. Settle 36 frames, turn
/// +40°, -40°, 0 (108 frames), nod 25° down, 15° up, 0 (84 frames), hold.
fn pose(f: usize) -> (f32, f32) {
    let f = f as f32;
    let keys_yaw = [(36.0, 0.0), (66.0, 40.0), (114.0, -40.0), (144.0, 0.0)];
    let keys_nod = [(150.0, 0.0), (174.0, 25.0), (210.0, -15.0), (234.0, 0.0)];
    let at = |k: &[(f32, f32)]| -> f32 {
        if f <= k[0].0 {
            return k[0].1;
        }
        for w in k.windows(2) {
            if f <= w[1].0 {
                return w[0].1 + (w[1].1 - w[0].1) * ease((f - w[0].0) / (w[1].0 - w[0].0));
            }
        }
        k[k.len() - 1].1
    };
    (at(&keys_yaw).to_radians(), at(&keys_nod).to_radians())
}

fn posed(p: Point3, (yaw, nod): (f32, f32)) -> Point3 {
    let (s, c) = (yaw.sin(), yaw.cos());
    let q = [c * p[0] - s * p[1], s * p[0] + c * p[1], p[2]];
    // Nod: front (+X) goes down for nod > 0, about the neck point.
    let (s, c) = (nod.sin(), nod.cos());
    let z = q[2] + 0.1;
    [c * q[0] + s * z, q[1], -s * q[0] + c * z - 0.1]
}

fn peak_rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM:"))
                .and_then(|l| l.split_whitespace().nth(1)?.parse().ok())
        })
        .unwrap_or(0)
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut o = ClothOptions::default();
    o.gravity = [0.0, 0.0, -9.81];
    // A soft cotton twill: 250 g/m², firm in stretch, soft in shear and
    // bending (an unstructured crown slouches onto the head).
    o.density = 0.25;
    o.stretch = 20000.0;
    o.shear = 90.0;
    o.bend = 1e-7;
    let (mut res, mut frames, mut structured, mut still, mut pin_head) =
        (24usize, 240usize, false, false, false);
    // Structured: the front panels backed with buckram, 300x the bend (3e-5)
    // and 50x the stretch and shear.
    let (mut front_bend, mut front_stretch) = (300.0f32, 50.0f32);
    let mut out: Option<String> = None;
    let mut k = 1;
    while k < a.len() {
        let val = || a[k + 1].parse::<f32>().unwrap();
        match a[k].as_str() {
            "--structured" => structured = true,
            "--still" => still = true,
            "--pin-head" => pin_head = true,
            x => {
                match x {
                    "--res" => res = val() as usize,
                    "--substeps" => o.substeps = val() as u32,
                    "--frames" => frames = val() as usize,
                    "--bend" => o.bend = val(),
                    "--shear" => o.shear = val(),
                    "--front-bend" => front_bend = val(),
                    "--front-stretch" => front_stretch = val(),
                    "--out" => out = Some(a[k + 1].clone()),
                    _ => panic!("unknown option {x}"),
                }
                k += 1;
            }
        }
        k += 1;
    }
    let zb = (HEAD_R * HEAD_R - (BAND_R - o.thickness).powi(2)).sqrt();
    let c = cap(res, zb);
    if structured {
        o.bend_scale = c
            .front_v
            .iter()
            .map(|&f| if f { front_bend } else { 1.0 })
            .collect();
        o.stretch_scale = c
            .front_v
            .iter()
            .map(|&f| if f { front_stretch } else { 1.0 })
            .collect();
    }
    let cloth = Mesh::from_polygons(&c.v, &c.f).expect("cap mesh");
    let (h0, b0, b_look) = (head(), bill(zb, BILL_GAP), bill(zb, 0.0));
    let t0 = Instant::now();
    let mut cols = vec![
        ClothCollider::new_moving(&h0).unwrap(),
        ClothCollider::new_moving(&b0).unwrap(),
    ];
    let mut sim = ClothSim::new(&cloth, &c.band_front, &o).expect("cloth");
    if pin_head {
        cols.truncate(1);
        sim.bind_pins(&cols[0], 0, &c.band_front).expect("bind");
    } else {
        sim.bind_pins(&cols[1], 1, &c.band_front).expect("bind");
    }
    let setup_ms = t0.elapsed().as_secs_f64() * 1e3;
    let mut frame_ms = Vec::with_capacity(frames);
    let keep = out.is_some();
    let mut bins: [Vec<u8>; 3] = Default::default();
    let push = |b: &mut Vec<u8>, ps: &[Point3]| {
        for q in ps {
            for x in q {
                b.extend_from_slice(&x.to_le_bytes());
            }
        }
    };
    if keep {
        push(&mut bins[0], sim.positions());
        push(&mut bins[1], h0.positions());
        push(&mut bins[2], b_look.positions());
    }
    for f in 1..=frames {
        let ps = if still { (0.0, 0.0) } else { pose(f) };
        let hp: Vec<Point3> = h0.positions().iter().map(|&p| posed(p, ps)).collect();
        let bp: Vec<Point3> = b0.positions().iter().map(|&p| posed(p, ps)).collect();
        let t = Instant::now();
        let poses = [Some(&hp[..]), Some(&bp[..])];
        let nc = cols.len();
        sim.step_frame_moving(&mut cols, &poses[..nc])
            .expect("step");
        frame_ms.push(t.elapsed().as_secs_f64() * 1e3);
        if keep {
            push(&mut bins[0], sim.positions());
            push(&mut bins[1], &hp);
            let lp: Vec<Point3> = b_look.positions().iter().map(|&p| posed(p, ps)).collect();
            push(&mut bins[2], &lp);
        }
    }
    let total: f64 = frame_ms.iter().sum();
    let mut sorted = frame_ms.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let pct = |q: f64| sorted[((sorted.len() - 1) as f64 * q).round() as usize];
    let refs: Vec<&ClothCollider> = cols.iter().collect();
    let rep = sim.report(&refs);
    let (pen_head, pen_bill) = (
        sim.report(&refs[..1]).penetrations,
        sim.report(&refs[1..]).penetrations,
    );
    let _ = pin_head;
    let summary = format!(
        "{{\"verts\":{},\"res\":{},\"substeps\":{},\"structured\":{},\"bend\":{:e},\"frames\":{},\"setup_ms\":{:.2},\"frames_ms\":{:.1},\"ms_mean\":{:.3},\"ms_median\":{:.3},\"ms_p95\":{:.3},\"ms_max\":{:.3},\"sim_bytes\":{},\"peak_rss_kb\":{},\"p95_strain\":{:.5},\"max_strain\":{:.5},\"penetrations\":{},\"pen_head\":{},\"pen_bill\":{},\"pin_drift\":{:e}}}",
        c.v.len(), res, o.substeps, structured, o.bend, frames, setup_ms, total, total / frames as f64, pct(0.5), pct(0.95),
        pct(1.0), sim.memory_bytes(), peak_rss_kb(), rep.p95_strain, rep.max_strain, rep.penetrations, pen_head, pen_bill, sim.pin_drift(&refs)
    );
    println!("{summary}");
    if let Some(dir) = out {
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = String::new();
        let faces = |m: &Mesh| -> Vec<Vec<u32>> {
            m.faces()
                .map(|fc| m.face_vertices(fc).map(|v| v.index() as u32).collect())
                .collect()
        };
        write!(
            s,
            "{{\"fps\":{},\"frames\":{},\"nv\":{},\"cloth\":{{\"verts\":{:?},\"faces\":{:?},\"look\":{:?}}},\"band_front\":{:?},\"head\":{{\"nverts\":{},\"faces\":{:?}}},\"bill\":{{\"nverts\":{},\"faces\":{:?}}},\"bill_collide\":{{\"verts\":{:?},\"faces\":{:?}}},\"poses\":{:?},\"head_r\":{},\"result\":{}}}",
            o.fps, frames, c.v.len(), c.v, c.f, c.look, c.band_front, h0.num_vertices(), faces(&h0), b_look.num_vertices(), faces(&b_look), b0.positions(), faces(&b0),
            (0..=frames).map(|f| if still { (0.0, 0.0) } else { pose(f) }).map(|(y, n)| [y, n]).collect::<Vec<_>>(), HEAD_R, summary
        )
        .unwrap();
        std::fs::write(format!("{dir}/scene.json"), s).unwrap();
        for (name, b) in ["frames.bin", "head.bin", "bill.bin"].iter().zip(&bins) {
            std::fs::write(format!("{dir}/{name}"), b).unwrap();
        }
    }
}
