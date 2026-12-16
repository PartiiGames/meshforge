//! Cap scenes for the stiff-cloth runs (shared by the `cloth_cap` example
//! and the `cloth-hat` bench bin's sweep): a six-panel and a five-panel
//! crown on a head form (a sphere, radius 0.10 m), the front band bound to
//! a rigid bill, a settle, a head turn and a nod; and the shape measures
//! (`meshforge::ops::cloth::shape_metrics`) on the result.
#![allow(dead_code)]

use meshforge::math::Point3;
use meshforge::ops::cloth::shape_metrics::{crease_angles, curvature_sign_changes, rigid_deviation, smooth_residual, VertexLine, RIPPLE_CURVATURE, RIPPLE_SMOOTHING};
use meshforge::ops::cloth::{ClothCollider, ClothOptions, ClothSim};
use meshforge::Mesh;
use std::f32::consts::PI;
use std::time::Instant;

pub const HEAD_R: f32 = 0.10;
pub const BAND_R: f32 = 0.096;
pub const CROWN_H: f32 = 0.085;
/// The band is pinned to the bill over ±PIN_HALF_DEG about the front, the
/// bill's own span.
pub const PIN_HALF_DEG: f32 = 65.0;
pub const BILL_HALF_DEG: f32 = 65.0;
/// The bill as a collider starts this far out from the band (the rendered
/// bill reaches the band). Pins are bound across the gap and follow it
/// rigidly.
pub const BILL_GAP: f32 = 0.012;
/// Five-panel cap: how far the front fold stands out of the round crown
/// (a fraction of the ring's radius at the front centre).
pub const FOLD_PEAK: f32 = 0.15;

/// Panel layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Panels {
    /// Six panels (seams every 60°, one at the front centre).
    Six,
    /// Five panels: one wide front panel (±60°) folded at the front centre
    /// (a sharp rest crease), two sides (to ±130°) and two backs.
    Five,
}

pub struct Cap {
    pub v: Vec<Point3>,
    pub f: Vec<Vec<u32>>,
    /// Per face: 0 back or side panel, 1 front panel, 2 seam, 3 button.
    pub look: Vec<u8>,
    pub front_v: Vec<bool>,
    /// Back panels' vertices: azimuth within 60° of the back (-X).
    pub back_v: Vec<bool>,
    pub band_front: Vec<u32>,
    /// Lines over the back panels: meridians (band to the top, every
    /// fourth column) and rings (their back arcs).
    pub back_lines: Vec<VertexLine>,
    /// Lines over the front panel(s), the same way.
    pub front_lines: Vec<VertexLine>,
    /// Hinges along the front fold (five panels; empty for six):
    /// `[a, b, c, d]`, edge `a`-`b`, apexes `c`, `d`.
    pub fold: Vec<[u32; 4]>,
}

/// Azimuth in (-π, π] of a point about Z.
fn azimuth(q: &Point3) -> f32 {
    q[1].atan2(q[0])
}

/// The front fold: the factor on a ring's radius at azimuth `a`: the
/// front panel (|a| <= 60°) stands out of the round crown by up to `peak`
/// at its centre, falling off as `(1 - |a| / 60°)²`, so its two halves meet
/// at a ridge (a crease) at a = 0 and join the side panels smoothly.
fn fold_factor(a: f32, peak: f32) -> f32 {
    let t = 1.0 - a.abs() / (PI / 3.0);
    if t <= 0.0 {
        1.0
    } else {
        1.0 + peak * t * t
    }
}

pub fn cap(p: usize, zb: f32, panels: Panels) -> Cap {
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
    for (k, &(r, z, n)) in rings.iter().enumerate() {
        start.push(v.len() as u32);
        // Five panels: the fold grows in over the first two rings (the
        // band stays round, on the bill).
        let ramp = (k as f32 / 2.0).min(1.0);
        for j in 0..n {
            let a = 2.0 * PI * j as f32 / n as f32;
            let a = if a > PI { a - 2.0 * PI } else { a };
            let rr = match panels {
                Panels::Six => r,
                Panels::Five => r * (1.0 + ramp * (fold_factor(a, FOLD_PEAK) - 1.0)),
            };
            v.push([rr * a.cos(), rr * a.sin(), z]);
        }
    }
    let top = v.len() as u32;
    v.push([0.0, 0.0, zb + CROWN_H]);
    let mut f: Vec<Vec<u32>> = Vec::new();
    let mut look = Vec::new();
    // Column `j` of `n` (between vertices j and j+1): panel and seam.
    let seams_five = [-130.0f32, -60.0, 60.0, 130.0, 180.0].map(|d| d.to_radians());
    let kind = |j: usize, n: usize, ring: usize| -> u8 {
        if ring + 2 >= rings.len() || n % 6 != 0 {
            return 3;
        }
        match panels {
            Panels::Six => {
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
            }
            Panels::Five => {
                let da = 2.0 * PI / n as f32;
                let a = da * (j as f32 + 0.5);
                let a = if a > PI { a - 2.0 * PI } else { a };
                let near = seams_five.iter().any(|&s| {
                    let mut d = (a - s).abs();
                    if d > PI {
                        d = 2.0 * PI - d;
                    }
                    d < 0.75 * da
                });
                if near {
                    2
                } else if a.abs() < PI / 3.0 {
                    1
                } else {
                    0
                }
            }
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
    let horiz = |q: &Point3| q[0] * q[0] + q[1] * q[1] > 1e-8;
    // Front panels' vertices: azimuth within 60° of the front (+X).
    let front_v = v.iter().map(|q| azimuth(q).abs() <= PI / 3.0 + 1e-4 && horiz(q)).collect();
    let back_v: Vec<bool> = v.iter().map(|q| azimuth(q).abs() >= 2.0 * PI / 3.0 - 1e-4 && horiz(q)).collect();
    // Lines: meridians every fourth column and ring arcs, within 60° of
    // the centre azimuth `c`.
    let lines_about = |c: f32| -> Vec<VertexLine> {
        let within = |a: f32| {
            let mut d = (a - c).abs();
            if d > PI {
                d = 2.0 * PI - d;
            }
            d <= PI / 3.0 + 1e-4
        };
        let mut out = Vec::new();
        for j in (0..n0).step_by(4) {
            if !within(2.0 * PI * j as f32 / n0 as f32) {
                continue;
            }
            let mut line = Vec::new();
            for (k, &(_, _, n)) in rings.iter().enumerate() {
                if (j * n) % n0 != 0 {
                    break;
                }
                line.push(start[k] + (j * n / n0) as u32);
            }
            if line.len() >= 3 {
                out.push(VertexLine { verts: line, closed: false });
            }
        }
        for (k, &(_, _, n)) in rings.iter().enumerate().skip(1) {
            // The arc in azimuth order from c - 60° to c + 60°.
            let mut arc: Vec<(i64, u32)> = (0..n)
                .filter(|&j| within(2.0 * PI * j as f32 / n as f32))
                .map(|j| {
                    let mut jj = j as i64;
                    if c.abs() < 1.0 && j > n / 2 {
                        jj -= n as i64;
                    }
                    (jj, start[k] + j as u32)
                })
                .collect();
            arc.sort_unstable();
            if arc.len() >= 3 {
                out.push(VertexLine { verts: arc.into_iter().map(|a| a.1).collect(), closed: false });
            }
        }
        out
    };
    let back_lines = lines_about(PI);
    let front_lines = lines_about(0.0);
    let mut fold = Vec::new();
    if panels == Panels::Five {
        for k in 1..rings.len() - 1 {
            let (na, nb) = (rings[k].2, rings[k + 1].2);
            if na != nb {
                continue;
            }
            let (a, b) = (start[k], start[k + 1]);
            fold.push([a, b, a + 1, a + na as u32 - 1]);
        }
    }
    let band_front = (0..n0 as u32)
        .filter(|&j| {
            let a = 2.0 * PI * j as f32 / n0 as f32;
            let a = if a > PI { a - 2.0 * PI } else { a };
            a.abs() <= PIN_HALF_DEG.to_radians() + 1e-4
        })
        .map(|j| start[0] + j)
        .collect();
    Cap { v, f, look, front_v, back_v, band_front, back_lines, front_lines, fold }
}

/// The bill: a closed slab 3 mm thick, its inner edge on the band circle
/// (±65° about the front), from `start` out from the band (0 for the
/// rendered bill), its top 2 mm below the band, reaching 7.5 cm forward, pitched down 10° and
/// curved down at the sides.
pub fn bill(zb: f32, start: f32) -> Mesh {
    bill_r(zb, start, BAND_R)
}

/// [`bill`] for a band of radius `band_r`.
pub fn bill_r(zb: f32, start: f32, band_r: f32) -> Mesh {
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
                let r = band_r + 0.001 + start + u * (reach - start);
                let s = (a / half).powi(2);
                let t = (r - band_r) / len;
                let z = zb - 0.002 - 0.176 * (r - band_r) - 0.012 * s * t - 0.003 * layer as f32;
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

pub fn head() -> Mesh {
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
pub fn pose(f: usize) -> (f32, f32) {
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

pub fn posed(p: Point3, (yaw, nod): (f32, f32)) -> Point3 {
    let (s, c) = (yaw.sin(), yaw.cos());
    let q = [c * p[0] - s * p[1], s * p[0] + c * p[1], p[2]];
    // Nod: front (+X) goes down for nod > 0, about the neck point.
    let (s, c) = (nod.sin(), nod.cos());
    let z = q[2] + 0.1;
    [c * q[0] + s * z, q[1], -s * q[0] + c * z - 0.1]
}

pub fn peak_rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM:"))
                .and_then(|l| l.split_whitespace().nth(1)?.parse().ok())
        })
        .unwrap_or(0)
}


/// The inverse of [`posed`]: world back to the head's rest frame.
pub fn unposed(p: Point3, (yaw, nod): (f32, f32)) -> Point3 {
    let (s, c) = (nod.sin(), nod.cos());
    let z = p[2] + 0.1;
    let q = [c * p[0] - s * z, p[1], s * p[0] + c * z - 0.1];
    let (s, c) = (yaw.sin(), yaw.cos());
    [c * q[0] + s * q[1], -s * q[0] + c * q[1], q[2]]
}

/// A cap run's setup.
#[derive(Clone, Debug)]
pub struct CapRun {
    pub panels: Panels,
    pub res: usize,
    pub frames: usize,
    pub structured: bool,
    pub still: bool,
    pub front_bend: f32,
    pub front_stretch: f32,
    /// Shape-matching stiffness on the front panel(s) and on the rest.
    pub shape_front: f32,
    pub shape_back: f32,
    pub bill_gap: f32,
    pub opts: ClothOptions,
}

impl Default for CapRun {
    fn default() -> Self {
        let mut o = ClothOptions::default();
        o.gravity = [0.0, 0.0, -9.81];
        // The original soft cotton twill: 250 g/m², firm in stretch, soft
        // in shear and bending (an unstructured crown slouches).
        o.density = 0.25;
        o.stretch = 20000.0;
        o.shear = 90.0;
        o.bend = 1e-7;
        CapRun {
            panels: Panels::Six,
            res: 24,
            frames: 240,
            structured: false,
            still: false,
            front_bend: 300.0,
            front_stretch: 50.0,
            shape_front: 0.0,
            shape_back: 0.0,
            bill_gap: BILL_GAP,
            opts: o,
        }
    }
}

/// What a cap run gives: the cloth every frame (frame 0 = rest), the
/// colliders' poses, times, and the scene.
pub struct CapResult {
    /// The run's `--res`.
    pub res: usize,
    pub cap: Cap,
    pub frames: Vec<Vec<Point3>>,
    pub poses: Vec<(f32, f32)>,
    pub frame_ms: Vec<f64>,
    pub setup_ms: f64,
    pub sim_bytes: usize,
    pub clusters: usize,
    pub max_strain: f32,
    pub p95_strain: f32,
    pub pen_head: usize,
    pub pen_bill: usize,
    pub pin_drift: f32,
    pub head: Mesh,
    pub bill_look: Mesh,
    pub bill_collide: Mesh,
    pub mesh: Mesh,
    pub failed: Option<String>,
}

pub fn run_cap(r: &CapRun) -> CapResult {
    let mut o = r.opts.clone();
    let zb = (HEAD_R * HEAD_R - (BAND_R - o.thickness).powi(2)).sqrt();
    let c = cap(r.res, zb, r.panels);
    if r.structured {
        o.bend_scale = c.front_v.iter().map(|&f| if f { r.front_bend } else { 1.0 }).collect();
        o.stretch_scale = c.front_v.iter().map(|&f| if f { r.front_stretch } else { 1.0 }).collect();
    }
    if r.shape_front > 0.0 || r.shape_back > 0.0 {
        o.shape_stiffness = c.front_v.iter().map(|&f| if f { r.shape_front } else { r.shape_back }).collect();
    }
    let cloth = Mesh::from_polygons(&c.v, &c.f).expect("cap mesh");
    let (h0, b0, b_look) = (head(), bill(zb, r.bill_gap), bill(zb, 0.0));
    let t0 = Instant::now();
    let mut cols = vec![ClothCollider::new_moving(&h0).unwrap(), ClothCollider::new_moving(&b0).unwrap()];
    let mut sim = ClothSim::new(&cloth, &c.band_front, &o).expect("cloth");
    sim.bind_pins(&cols[1], 1, &c.band_front).expect("bind");
    let setup_ms = t0.elapsed().as_secs_f64() * 1e3;
    let mut frames = vec![sim.positions().to_vec()];
    let mut poses = vec![(0.0, 0.0)];
    let mut frame_ms = Vec::with_capacity(r.frames);
    let mut failed = None;
    for f in 1..=r.frames {
        let ps = if r.still { (0.0, 0.0) } else { pose(f) };
        let hp: Vec<Point3> = h0.positions().iter().map(|&p| posed(p, ps)).collect();
        let bp: Vec<Point3> = b0.positions().iter().map(|&p| posed(p, ps)).collect();
        let t = Instant::now();
        let res = sim.step_frame_moving(&mut cols, &[Some(&hp[..]), Some(&bp[..])]);
        frame_ms.push(t.elapsed().as_secs_f64() * 1e3);
        if let Err(e) = res {
            failed = Some(format!("frame {f}: {e}"));
            break;
        }
        frames.push(sim.positions().to_vec());
        poses.push(ps);
    }
    let refs: Vec<&ClothCollider> = cols.iter().collect();
    let rep = sim.report(&refs);
    CapResult {
        res: r.res,
        frames,
        poses,
        frame_ms,
        setup_ms,
        sim_bytes: sim.memory_bytes(),
        clusters: sim.shape_clusters().0,
        max_strain: rep.max_strain,
        p95_strain: rep.p95_strain,
        pen_head: sim.report(&refs[..1]).penetrations,
        pen_bill: sim.report(&refs[1..]).penetrations,
        pin_drift: sim.pin_drift(&refs),
        head: h0,
        bill_look: b_look,
        bill_collide: b0,
        mesh: cloth,
        failed,
        cap: c,
    }
}

/// Shape measures of a cap run (lengths in mm).
#[derive(Clone, Debug, Default)]
pub struct CapShape {
    /// Back panels: smooth residual RMS / max (mm), curvature sign
    /// changes (last frame, and the most on any frame), rigid deviation
    /// from rest (max, mm).
    pub back_res_rms: f32,
    pub back_res_max: f32,
    pub back_changes: usize,
    pub back_changes_worst: usize,
    pub back_dev_max: f32,
    /// Front panel(s): the same.
    pub front_res_max: f32,
    pub front_changes: usize,
    /// Front droop in the head's frame: the front vertices' drop below
    /// their rest height (mean, max; last frame, mm), and the worst max.
    pub front_droop_mean: f32,
    pub front_droop_max: f32,
    pub front_droop_worst: f32,
    /// The whole cap's largest move from its rest place in the head's
    /// frame (mm, last frame).
    pub all_dev_max: f32,
    /// Five panels: the fold's dihedral change (mean, max, degrees) and
    /// its mean rest angle.
    pub fold_mean_deg: f32,
    pub fold_max_deg: f32,
    pub fold_rest_deg: f32,
    /// Largest jump of one vertex between frames (mm; a fling).
    pub max_jump: f32,
    /// Back sign changes on lines and stencils of fixed length
    /// ([`spaced_lines`]: the same physical lines and the same curvature
    /// stencil at any mesh resolution), last frame and worst frame.
    pub back_changes_spaced: usize,
    pub back_changes_spaced_worst: usize,
}

/// The resolution the stiff cap was tuned at (2,161 vertices): the sign
/// counts on [`spaced_lines`] sample every resolution at this one's density.
pub const SPACED_RES: usize = 18;

/// The back lines thinned to the density of the res-[`SPACED_RES`] cap,
/// for sign counts that compare across mesh resolutions: a line or vertex is
/// kept where `floor(index * ratio)` steps up (`ratio` = 18 / res, at most
/// 1), meridians and ring arcs counted apart. So at res 18 every line and
/// vertex is kept, and at res 36 every second one: the curvature stencil is
/// then about the res-18 edge long (5 mm), not one edge, and the lines
/// are about as many. The curvature of a ripple of height `a` over a
/// stencil `h` is about `2a / h²`: with one-edge stencils a fixed threshold
/// counts ever smaller ripples as the mesh gets finer (at 3.4 mm edges,
/// res 28, `RIPPLE_CURVATURE` is crossed by 12 µm).
pub fn spaced_lines(rest: &[Point3], lines: &[VertexLine], ratio: f32) -> Vec<VertexLine> {
    let ratio = ratio.min(1.0);
    let step = |i: usize| (i as f32 * ratio).floor() as i64;
    let (mut nm, mut na) = (0usize, 0usize);
    let (mut lm, mut la) = (-1i64, -1i64);
    let mut out = Vec::new();
    for l in lines {
        let (zmin, zmax) = l.verts.iter().fold((f32::MAX, f32::MIN), |a, &v| (a.0.min(rest[v as usize][2]), a.1.max(rest[v as usize][2])));
        let (n, last) = if zmax - zmin > 0.01 { (&mut nm, &mut lm) } else { (&mut na, &mut la) };
        let k = step(*n);
        *n += 1;
        if k == *last {
            continue;
        }
        *last = k;
        let mut verts = Vec::new();
        let mut lv = -1i64;
        for (i, &v) in l.verts.iter().enumerate() {
            let s = step(i);
            if s != lv {
                verts.push(v);
                lv = s;
            }
        }
        if verts.len() >= 3 {
            out.push(VertexLine { verts, closed: false });
        }
    }
    out
}

pub fn cap_shape(r: &CapResult) -> CapShape {
    let c = &r.cap;
    let rest = &r.frames[0];
    let last = r.frames.last().unwrap();
    let ids = |m: &Vec<bool>| -> Vec<u32> { (0..m.len() as u32).filter(|&v| m[v as usize]).collect() };
    let (back, front) = (ids(&c.back_v), ids(&c.front_v));
    let all: Vec<u32> = (0..rest.len() as u32).collect();
    let (back_res_rms, back_res_max) = smooth_residual(&r.mesh, rest, last, &back, RIPPLE_SMOOTHING);
    let (_, front_res_max) = smooth_residual(&r.mesh, rest, last, &front, RIPPLE_SMOOTHING);
    let changes = |fr: &[Point3], l: &[VertexLine]| curvature_sign_changes(&r.mesh, rest, fr, l, RIPPLE_CURVATURE).0;
    let back_changes = changes(last, &c.back_lines);
    let front_changes = changes(last, &c.front_lines);
    let back_changes_worst = r.frames.iter().skip(1).map(|fr| changes(fr, &c.back_lines)).max().unwrap_or(0);
    let spaced = spaced_lines(rest, &c.back_lines, SPACED_RES as f32 / r.res as f32);
    let back_changes_spaced = changes(last, &spaced);
    let back_changes_spaced_worst = r.frames.iter().skip(1).map(|fr| changes(fr, &spaced)).max().unwrap_or(0);
    let (_, back_dev_max) = rigid_deviation(rest, last, &all, &back);
    let head_frame = |f: usize| -> Vec<Point3> { r.frames[f].iter().map(|&p| unposed(p, r.poses[f])).collect() };
    let droop = |f: usize| -> (f32, f32) {
        let x = head_frame(f);
        let (mut s, mut m) = (0.0f32, 0.0f32);
        for &v in &front {
            let d = rest[v as usize][2] - x[v as usize][2];
            s += d;
            m = m.max(d);
        }
        (s / front.len().max(1) as f32, m)
    };
    let nf = r.frames.len() - 1;
    let (front_droop_mean, front_droop_max) = droop(nf);
    let front_droop_worst = (1..=nf).map(|f| droop(f).1).fold(0.0f32, f32::max);
    let xl = head_frame(nf);
    let all_dev_max = all
        .iter()
        .map(|&v| {
            let (a, b) = (rest[v as usize], xl[v as usize]);
            ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
        })
        .fold(0.0f32, f32::max);
    let (fm, fx, f0) = if c.fold.is_empty() { (0.0, 0.0, 0.0) } else { crease_angles(rest, last, &c.fold) };
    let mut max_jump = 0.0f32;
    for w in r.frames.windows(2) {
        for (a, b) in w[0].iter().zip(&w[1]) {
            max_jump = max_jump.max(((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt());
        }
    }
    CapShape {
        back_res_rms: back_res_rms * 1e3,
        back_res_max: back_res_max * 1e3,
        back_changes,
        back_changes_worst,
        back_dev_max: back_dev_max * 1e3,
        front_res_max: front_res_max * 1e3,
        front_changes,
        front_droop_mean: front_droop_mean * 1e3,
        front_droop_max: front_droop_max * 1e3,
        front_droop_worst: front_droop_worst * 1e3,
        all_dev_max: all_dev_max * 1e3,
        fold_mean_deg: fm.to_degrees(),
        fold_max_deg: fx.to_degrees(),
        fold_rest_deg: f0.to_degrees(),
        max_jump: max_jump * 1e3,
        back_changes_spaced,
        back_changes_spaced_worst,
    }
}

/// Mean and max distance between two runs' cloths over frames 1.. (mm;
/// the worst frame), e.g. against a 256-substep reference.
pub fn vs_reference(a: &[Vec<Point3>], b: &[Vec<Point3>]) -> (f32, f32) {
    let n = a.len().min(b.len());
    let (mut mean_worst, mut max_worst) = (0.0f32, 0.0f32);
    for f in 1..n {
        let (mut s, mut m) = (0.0f32, 0.0f32);
        for (p, q) in a[f].iter().zip(&b[f]) {
            let d = ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt();
            s += d;
            m = m.max(d);
        }
        mean_worst = mean_worst.max(s / a[f].len() as f32);
        max_worst = max_worst.max(m);
    }
    (mean_worst * 1e3, max_worst * 1e3)
}
