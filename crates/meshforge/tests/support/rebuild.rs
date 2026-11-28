//! Test-only rebuild of hlab's shoulder and elbow correctives for a given
//! weight set (eval harness, never the library API).
//!
//! hlab builds each limb corrective as "DQS minus LBS at sample poses, from
//! whatever weights are in place" (hlab handover, 2026-11-28), and drives it
//! with the runtime rules of `CORRECTIVES.md` (`shoulder_grid`, `hinge`).
//! Only the drivers are published, not hlab's fitting code (all rights
//! reserved, never read). This file rebuilds the deltas from that rule:
//!
//! - sample poses: every node of the shoulder grid (lift `lift0`·15 … 180,
//!   25 headings) with only the upper arm swung (minimal arc from its rest
//!   direction, so the rule's own driver reads exactly that node), and the
//!   elbow hinge at 10° steps over `from … to`;
//! - per sample pose and vertex the bind-space correction
//!   `C = M⁻¹ (DQS(rest) − LBS(rest))`, with `M = Σ wₖ Rₖ` the blended
//!   linear part of the skinning matrices, so `LBS(rest + C) = DQS(rest)`;
//! - the targets' deltas by least squares over the samples, with the rule's
//!   driver weights (the grid value at the node, the hinge ramp): per vertex
//!   `min Σₚ |Σₜ wₜ(p) Δₜ − Cₚ|²` (3 × 3 normal equations for the shoulder
//!   grid, 1 × 1 for the elbow).
//!
//! The rule's weights are hlab's (unchanged); only the deltas are rebuilt.
//! [`Rebuilt::check`] applies the same rebuild to hlab's own weights, so it
//! can be compared with hlab's shipped deltas (how faithful the rebuild is).
//! Inputs are all-rights-reserved and never committed; nothing here writes
//! a file.
#![allow(dead_code)]

use super::correctives::Correctives;
use meshforge::math::{cross, dot, length, mat4_mul, normalize, sub, Mat4, MAT4_IDENTITY};
use meshforge::weights::metrics::{fk, local_rotation_for_world_axis};
use meshforge::weights::{quantize_u8_255, Influences4};
use meshforge::{Point3, Skeleton};

type Quat = [f64; 4]; // x, y, z, w

fn quat_from_rot(m: &[[f64; 3]; 3]) -> Quat {
    // m[c][r] column-major.
    let (m00, m11, m22) = (m[0][0], m[1][1], m[2][2]);
    let tr = m00 + m11 + m22;
    let q = if tr > 0.0 {
        let s = (tr + 1.0).sqrt() * 2.0;
        [
            (m[1][2] - m[2][1]) / s,
            (m[2][0] - m[0][2]) / s,
            (m[0][1] - m[1][0]) / s,
            0.25 * s,
        ]
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
        [
            0.25 * s,
            (m[1][0] + m[0][1]) / s,
            (m[2][0] + m[0][2]) / s,
            (m[1][2] - m[2][1]) / s,
        ]
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        [
            (m[1][0] + m[0][1]) / s,
            0.25 * s,
            (m[2][1] + m[1][2]) / s,
            (m[2][0] - m[0][2]) / s,
        ]
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        [
            (m[2][0] + m[0][2]) / s,
            (m[2][1] + m[1][2]) / s,
            0.25 * s,
            (m[0][1] - m[1][0]) / s,
        ]
    };
    let l = q.iter().map(|x| x * x).sum::<f64>().sqrt();
    q.map(|x| x / l)
}

fn qmul(a: Quat, b: Quat) -> Quat {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

fn qrot(q: Quat, v: [f64; 3]) -> [f64; 3] {
    let p = qmul(qmul(q, [v[0], v[1], v[2], 0.0]), [-q[0], -q[1], -q[2], q[3]]);
    [p[0], p[1], p[2]]
}

/// Per joint: skinning matrix, its unit dual quaternion (real, dual) and
/// its 3 × 3 linear part.
struct JointXf {
    m: Mat4,
    real: Quat,
    dual: Quat,
}

fn joint_xfs(skel: &Skeleton, posed: &[Mat4]) -> Vec<JointXf> {
    (0..skel.bones.len())
        .map(|j| {
            let inv = skel.inverse_bind(j).unwrap_or(MAT4_IDENTITY);
            let m = mat4_mul(&posed[j], &inv);
            let r = [0, 1, 2].map(|c| {
                let v = [m[4 * c] as f64, m[4 * c + 1] as f64, m[4 * c + 2] as f64];
                let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-30);
                v.map(|x| x / l)
            });
            let real = quat_from_rot(&r);
            let t = [m[12] as f64, m[13] as f64, m[14] as f64, 0.0];
            let dual = qmul(t, real).map(|x| 0.5 * x);
            JointXf { m, real, dual }
        })
        .collect()
}

/// LBS and DQS [KCZO08] of one vertex (u8-quantised weights, as shipped),
/// plus the blended linear part `M` of LBS.
fn skin_both(p: Point3, w: &Influences4, xf: &[JointXf]) -> ([f64; 3], [f64; 3], [[f64; 3]; 3]) {
    let q = quantize_u8_255(&w.1);
    let pd = p.map(|x| x as f64);
    let mut lbs = [0f64; 3];
    let mut m3 = [[0f64; 3]; 3];
    let mut br = [0f64; 4];
    let mut bd = [0f64; 4];
    let mut pivot: Option<Quat> = None;
    for k in 0..4 {
        if q[k] == 0 {
            continue;
        }
        let f = q[k] as f64 / 255.0;
        let x = &xf[w.0[k] as usize];
        for c in 0..3 {
            for r in 0..3 {
                m3[c][r] += f * x.m[4 * c + r] as f64;
            }
        }
        for r in 0..3 {
            lbs[r] += f * (x.m[r] as f64 * pd[0]
                + x.m[4 + r] as f64 * pd[1]
                + x.m[8 + r] as f64 * pd[2]
                + x.m[12 + r] as f64);
        }
        let piv = *pivot.get_or_insert(x.real);
        let s = if (0..4).map(|i| piv[i] * x.real[i]).sum::<f64>() < 0.0 {
            -f
        } else {
            f
        };
        for i in 0..4 {
            br[i] += s * x.real[i];
            bd[i] += s * x.dual[i];
        }
    }
    let l = br.iter().map(|x| x * x).sum::<f64>().sqrt();
    if l < 1e-12 {
        return (lbs, lbs, m3);
    }
    let (br, bd) = (br.map(|x| x / l), bd.map(|x| x / l));
    let r = qrot(br, pd);
    let t = qmul(bd, [-br[0], -br[1], -br[2], br[3]]);
    let dqs = [r[0] + 2.0 * t[0], r[1] + 2.0 * t[1], r[2] + 2.0 * t[2]];
    (lbs, dqs, m3)
}

fn solve3(m: &[[f64; 3]; 3], b: [f64; 3]) -> Option<[f64; 3]> {
    // m[c][r]
    let a = |r: usize, c: usize| m[c][r];
    let det = a(0, 0) * (a(1, 1) * a(2, 2) - a(1, 2) * a(2, 1))
        - a(0, 1) * (a(1, 0) * a(2, 2) - a(1, 2) * a(2, 0))
        + a(0, 2) * (a(1, 0) * a(2, 1) - a(1, 1) * a(2, 0));
    if det.abs() < 1e-12 {
        return None;
    }
    let mut x = [0f64; 3];
    for i in 0..3 {
        let mut mm = *m;
        mm[i] = b;
        let ai = |r: usize, c: usize| mm[c][r];
        x[i] = (ai(0, 0) * (ai(1, 1) * ai(2, 2) - ai(1, 2) * ai(2, 1))
            - ai(0, 1) * (ai(1, 0) * ai(2, 2) - ai(1, 2) * ai(2, 0))
            + ai(0, 2) * (ai(1, 0) * ai(2, 1) - ai(1, 1) * ai(2, 0)))
            / det;
    }
    Some(x)
}

/// Bind-space correction `M⁻¹ (DQS − LBS)` per vertex in `verts`.
fn corrections(
    rest: &[Point3],
    w: &[Influences4],
    skel: &Skeleton,
    posed: &[Mat4],
    verts: &[usize],
) -> Vec<[f64; 3]> {
    let xf = joint_xfs(skel, posed);
    verts
        .iter()
        .map(|&v| {
            let (l, d, m) = skin_both(rest[v], &w[v], &xf);
            let e = [d[0] - l[0], d[1] - l[1], d[2] - l[2]];
            if e.iter().all(|x| x.abs() < 1e-9) {
                return [0.0; 3];
            }
            solve3(&m, e).unwrap_or([0.0; 3])
        })
        .collect()
}

fn find(s: &Skeleton, name: &str) -> Option<usize> {
    let base = name.rsplit(':').next().unwrap_or(name);
    s.bones
        .iter()
        .position(|b| b.name.rsplit(':').next().unwrap_or(&b.name) == base)
}

fn jp(m: &Mat4) -> Point3 {
    [m[12], m[13], m[14]]
}

fn b64(c: u8) -> f64 {
    let d = match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'-' => 62,
        _ => 63,
    };
    d as f64 / 63.0
}

/// A pose with joint `j` swung (minimal arc about its own origin) so that
/// the direction from `j` to `child` becomes `dir` (world).
fn swing(skel: &Skeleton, j: usize, child: usize, dir: Point3) -> Vec<Mat4> {
    let rest = fk(skel, &vec![None; skel.bones.len()]);
    let d0 = normalize(sub(jp(&rest[child]), jp(&rest[j])));
    let d1 = normalize(dir);
    let ax = cross(d0, d1);
    let s = length(ax);
    let c = dot(d0, d1).clamp(-1.0, 1.0);
    let mut local = vec![None; skel.bones.len()];
    if s > 1e-7 {
        local[j] = Some(local_rotation_for_world_axis(skel, j, ax, s.atan2(c)));
    } else if c < 0.0 {
        // 180°: any perpendicular axis.
        let p = if d0[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
        local[j] = Some(local_rotation_for_world_axis(
            skel,
            j,
            normalize(cross(d0, p)),
            std::f32::consts::PI,
        ));
    }
    fk(skel, &local)
}

fn quat_rotate_f32(q: [f64; 4], v: Point3) -> Point3 {
    let r = qrot(q, v.map(|x| x as f64));
    r.map(|x| x as f32)
}

fn quat_json(v: &serde_json::Value) -> [f64; 4] {
    let g = |i: usize| v.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0);
    let q = [g(0), g(1), g(2), g(3)];
    let l = q.iter().map(|x| x * x).sum::<f64>().sqrt();
    if l > 0.0 {
        q.map(|x| x / l)
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

/// Which corrective targets were rebuilt, and how close a rebuild from
/// hlab's weights is to hlab's shipped deltas.
pub struct Rebuilt {
    pub corr: Correctives,
    pub targets: Vec<usize>,
}

/// Delta accumulator for one rule: per vertex the normal equations.
struct Fit {
    k: usize,
    ata: Vec<f64>,           // k × k, shared by every vertex
    atb: Vec<Vec<[f64; 3]>>, // per vertex, k vectors
}

impl Fit {
    fn new(k: usize, nv: usize) -> Fit {
        Fit {
            k,
            ata: vec![0.0; k * k],
            atb: vec![vec![[0.0; 3]; k]; nv],
        }
    }
    fn add(&mut self, wt: &[f64], c: &[[f64; 3]]) {
        for i in 0..self.k {
            for j in 0..self.k {
                self.ata[i * self.k + j] += wt[i] * wt[j];
            }
        }
        for (v, cv) in c.iter().enumerate() {
            for i in 0..self.k {
                if wt[i] == 0.0 {
                    continue;
                }
                for d in 0..3 {
                    self.atb[v][i][d] += wt[i] * cv[d];
                }
            }
        }
    }
    /// Per target, per vertex delta. A small ridge keeps nearly collinear
    /// driver grids solvable.
    fn solve(&self) -> Vec<Vec<[f64; 3]>> {
        let k = self.k;
        let tr: f64 = (0..k).map(|i| self.ata[i * k + i]).sum::<f64>() / k as f64;
        let mut a = self.ata.clone();
        for i in 0..k {
            a[i * k + i] += 1e-6 * tr.max(1e-12);
        }
        // Invert k × k (k ≤ 3) by Gauss-Jordan.
        let mut inv = vec![0.0; k * k];
        for i in 0..k {
            inv[i * k + i] = 1.0;
        }
        for c in 0..k {
            let p = (c..k)
                .max_by(|&x, &y| a[x * k + c].abs().total_cmp(&a[y * k + c].abs()))
                .unwrap();
            for j in 0..k {
                a.swap(c * k + j, p * k + j);
                inv.swap(c * k + j, p * k + j);
            }
            let d = a[c * k + c];
            for j in 0..k {
                a[c * k + j] /= d;
                inv[c * k + j] /= d;
            }
            for r in 0..k {
                if r != c {
                    let f = a[r * k + c];
                    for j in 0..k {
                        a[r * k + j] -= f * a[c * k + j];
                        inv[r * k + j] -= f * inv[c * k + j];
                    }
                }
            }
        }
        let mut out = vec![vec![[0.0; 3]; self.atb.len()]; k];
        for (v, b) in self.atb.iter().enumerate() {
            for t in 0..k {
                for d in 0..3 {
                    out[t][v][d] = (0..k).map(|j| inv[t * k + j] * b[j][d]).sum();
                }
            }
        }
        out
    }
}

/// How a target's delta is taken from the sample corrections.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    /// Least squares over every sample pose, weighted by the driver.
    Ls,
    /// The correction at the sample pose where the target's driver peaks
    /// (grid node with the largest value, least of the other targets;
    /// the hinge's `to`), divided by the driver value there.
    Peak,
}

/// [`rebuild_with`] in the default mode ([`Mode::Peak`], with the length
/// cap of the shipped targets).
pub fn rebuild(
    base: &Correctives,
    skel: &Skeleton,
    rest: &[Point3],
    w: &[Influences4],
    verts: &[usize],
) -> Rebuilt {
    rebuild_with(base, skel, rest, w, verts, Mode::Peak, true)
}

/// Rebuilds every `shoulder_grid` and elbow `hinge` target of `base` for
/// weights `w`, on vertices `verts` (the rest of each delta is zero). Other
/// targets (knuckle, fist, knee, hip, face) keep hlab's shipped deltas.
/// With `cap`, each vertex's delta is clamped to the largest delta length
/// of the shipped target (hlab's shipped targets all stop at one length
/// per body: a cap).
pub fn rebuild_with(
    base: &Correctives,
    skel: &Skeleton,
    rest: &[Point3],
    w: &[Influences4],
    verts: &[usize],
    mode: Mode,
    cap: bool,
) -> Rebuilt {
    let mut corr = base.clone();
    let mut rebuilt = Vec::new();
    let tid = |n: &str| base.names.iter().position(|x| x == n);
    let rest_pose = fk(skel, &vec![None; skel.bones.len()]);
    let nv = verts.len();
    let mut write = |corr: &mut Correctives, t: usize, d: &[[f64; 3]]| {
        let lim = if cap { base.max_delta(t) as f64 } else { f64::INFINITY };
        corr.deltas[t] = verts
            .iter()
            .zip(d)
            .filter(|(_, x)| x.iter().any(|c| c.abs() > 1e-7))
            .map(|(&v, x)| {
                let l = (x[0] * x[0] + x[1] * x[1] + x[2] * x[2]).sqrt();
                let k = if l > lim { lim / l } else { 1.0 };
                (v as u32, x.map(|c| (c * k) as f32))
            })
            .collect();
        rebuilt.push(t);
    };
    for r in base.rules.iter() {
        let bones: Option<Vec<usize>> = r["bones"]
            .as_array()
            .map(|a| a.iter().map(|b| find(skel, b.as_str().unwrap_or(""))).collect())
            .unwrap_or(None);
        let Some(b) = bones else { continue };
        let f = |k: &str| r[k].as_f64().unwrap_or(0.0);
        match r["curve"].as_str().unwrap_or("") {
            "shoulder_grid" if b.len() >= 3 => {
                let targets: Vec<usize> = r["targets"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|x| x.as_str().and_then(tid)).collect())
                    .unwrap_or_default();
                let grids: Vec<&[u8]> = r["grids"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(str::as_bytes)).collect())
                    .unwrap_or_default();
                if targets.len() != grids.len() || targets.is_empty() {
                    continue;
                }
                let nh = r["headings"].as_u64().unwrap_or(25) as usize;
                let (l0, ls, hs, sign) = (f("lift0") * f("lift_step"), f("lift_step"), f("heading_step"), f("sign"));
                let rows = grids[0].len() / nh;
                let q = quat_json(&r["chest_rest"]);
                let qi = [-q[0], -q[1], -q[2], q[3]];
                let chest = &rest_pose[b[0]];
                let mut fit = Fit::new(targets.len(), nv);
                // Peak node per target: largest own value, then least of the others.
                let peak: Vec<(usize, usize)> = (0..targets.len())
                    .map(|t| {
                        let mut best = (0usize, 0usize);
                        let mut key = (f64::NEG_INFINITY, f64::NEG_INFINITY);
                        for row in 0..rows {
                            for c in 0..nh {
                                let own = b64(grids[t][row * nh + c]);
                                let others: f64 = (0..targets.len())
                                    .filter(|&u| u != t)
                                    .map(|u| b64(grids[u][row * nh + c]))
                                    .sum();
                                if (own, -others) > key {
                                    key = (own, -others);
                                    best = (row, c);
                                }
                            }
                        }
                        best
                    })
                    .collect();
                let mut peak_d: Vec<Vec<[f64; 3]>> = vec![Vec::new(); targets.len()];
                for row in 0..rows {
                    let lift = (l0 + ls * row as f64).to_radians();
                    for c in 0..nh {
                        let wt: Vec<f64> = grids.iter().map(|g| b64(g[row * nh + c])).collect();
                        let heading = (-180.0 + hs * c as f64).to_radians();
                        let d_rule = [
                            (sign * lift.sin() * heading.cos()) as f32,
                            (-lift.cos()) as f32,
                            (lift.sin() * heading.sin()) as f32,
                        ];
                        let d_chest = quat_rotate_f32(qi, d_rule);
                        let rc = [0, 1, 2].map(|k| normalize([chest[4 * k], chest[4 * k + 1], chest[4 * k + 2]]));
                        let dir = [0, 1, 2].map(|i| (0..3).map(|k| rc[k][i] * d_chest[k]).sum::<f32>());
                        let pose = swing(skel, b[1], b[2], dir);
                        let cs = corrections(rest, w, skel, &pose, verts);
                        for (t, pk) in peak.iter().enumerate() {
                            if *pk == (row, c) && wt[t] > 0.0 {
                                peak_d[t] = cs.iter().map(|x| x.map(|y| y / wt[t])).collect();
                            }
                        }
                        if mode == Mode::Ls {
                            fit.add(&wt, &cs);
                        }
                    }
                }
                let ds = match mode {
                    Mode::Ls => fit.solve(),
                    Mode::Peak => peak_d,
                };
                for (t, d) in targets.iter().zip(ds) {
                    if d.len() == nv {
                        write(&mut corr, *t, &d);
                    }
                }
            }
            "hinge" if b.len() >= 3 => {
                let Some(t) = r["target"].as_str().and_then(tid) else { continue };
                if !base.names[t].contains("elbow") {
                    continue;
                }
                // Bend the middle joint about the axis that closes the
                // angle between the bone vectors (rest bend plane, or the
                // rig's forward axis if straight).
                let (p0, p1, p2) = (jp(&rest_pose[b[0]]), jp(&rest_pose[b[1]]), jp(&rest_pose[b[2]]));
                let (v1, v2) = (normalize(sub(p1, p0)), normalize(sub(p2, p1)));
                let mut ax = cross(v1, v2);
                if length(ax) < 1e-3 {
                    ax = cross(v1, [0.0, 0.0, 1.0]);
                }
                let ax = normalize(ax);
                let a0 = dot(v1, v2).clamp(-1.0, 1.0).acos().to_degrees() as f64;
                let (from, to, power) = (f("from"), f("to"), f("power"));
                let mut fit = Fit::new(1, nv);
                if mode == Mode::Peak {
                    let mut local = vec![None; skel.bones.len()];
                    local[b[1]] = Some(local_rotation_for_world_axis(
                        skel,
                        b[1],
                        ax,
                        ((to - a0) as f32).to_radians(),
                    ));
                    let d = corrections(rest, w, skel, &fk(skel, &local), verts);
                    write(&mut corr, t, &d);
                    continue;
                }
                let mut a = from.max(a0);
                while a <= to + 1e-6 {
                    let wt = ((a - from) / (to - from)).clamp(0.0, 1.0).powf(power);
                    let mut local = vec![None; skel.bones.len()];
                    local[b[1]] = Some(local_rotation_for_world_axis(
                        skel,
                        b[1],
                        ax,
                        ((a - a0) as f32).to_radians(),
                    ));
                    let pose = fk(skel, &local);
                    fit.add(&[wt], &corrections(rest, w, skel, &pose, verts));
                    a += 10.0;
                }
                write(&mut corr, t, &fit.solve()[0]);
            }
            _ => {}
        }
    }
    Rebuilt {
        corr,
        targets: rebuilt,
    }
}

impl Rebuilt {
    /// Per rebuilt target against `shipped`: (name, |shipped| max mm,
    /// |rebuilt| max mm, relative L2 error, cosine) over the union of
    /// vertices.
    pub fn check(&self, shipped: &Correctives) -> Vec<(String, f32, f32, f32, f32)> {
        self.targets
            .iter()
            .map(|&t| {
                let mut a: std::collections::BTreeMap<u32, (Point3, Point3)> = Default::default();
                for &(v, d) in &shipped.deltas[t] {
                    a.entry(v).or_insert(([0.0; 3], [0.0; 3])).0 = d;
                }
                for &(v, d) in &self.corr.deltas[t] {
                    a.entry(v).or_insert(([0.0; 3], [0.0; 3])).1 = d;
                }
                let (mut ss, mut rr, mut sr, mut ee) = (0f64, 0f64, 0f64, 0f64);
                let (mut ms, mut mr) = (0f32, 0f32);
                for (s, r) in a.values() {
                    ss += dot(*s, *s) as f64;
                    rr += dot(*r, *r) as f64;
                    sr += dot(*s, *r) as f64;
                    let e = sub(*s, *r);
                    ee += dot(e, e) as f64;
                    ms = ms.max(length(*s));
                    mr = mr.max(length(*r));
                }
                (
                    shipped.names[t].clone(),
                    1e3 * ms,
                    1e3 * mr,
                    (ee / ss.max(1e-30)).sqrt() as f32,
                    (sr / (ss * rr).sqrt().max(1e-30)) as f32,
                )
            })
            .collect()
    }
}
